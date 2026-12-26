import Foundation
import Security

/// The signed-in Halterio account as the phone keeps it: who, which
/// workspace, and the token pair. One Keychain item, this device only, never
/// synced or backed up, like the Direct Link key (`LinkIdentity`).
struct StoredAccount: Codable, Sendable, Equatable {
    var info: AccountInfo
    var accessToken: String
    var refreshToken: String
}

/// Where the account is kept. Calls are safe from any thread: the token
/// listener writes from a link thread, before the new pair is used
/// (WorkOS refresh tokens are single use).
final class AccountStore: Sendable {
    private let service: String
    private let account = "session"
    private let lock = NSLock()

    init(service: String = "dev.halterio.account") {
        self.service = service
    }

    func load() -> StoredAccount? {
        lock.withLock { read() }
    }

    func save(_ stored: StoredAccount) {
        lock.withLock { write(stored) }
    }

    /// The pair rotated: keep the new one with the account it belongs to.
    func update(accessToken: String, refreshToken: String) {
        lock.withLock {
            guard var stored = read() else { return }
            stored.accessToken = accessToken
            stored.refreshToken = refreshToken
            write(stored)
        }
    }

    func clear() {
        lock.withLock { _ = SecItemDelete(query() as CFDictionary) }
    }

    private func query() -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    private func read() -> StoredAccount? {
        var query = query()
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        guard SecItemCopyMatching(query as CFDictionary, &item) == errSecSuccess, let data = item as? Data else { return nil }
        return try? JSONDecoder().decode(StoredAccount.self, from: data)
    }

    private func write(_ stored: StoredAccount) {
        guard let data = try? JSONEncoder().encode(stored) else { return }
        let status = SecItemUpdate(query() as CFDictionary, [kSecValueData as String: data] as CFDictionary)
        guard status == errSecItemNotFound else { return }
        var item = query()
        item[kSecValueData as String] = data
        item[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        SecItemAdd(item as CFDictionary, nil)
    }
}

/// Keeps rotated tokens and tells the app when the sign-in ended. Called on
/// a link thread (`AccountListener`).
final class AccountTokenKeeper: AccountListener, @unchecked Sendable {
    private let store: AccountStore
    private let ended: @Sendable () -> Void

    init(store: AccountStore, ended: @escaping @Sendable () -> Void) {
        self.store = store
        self.ended = ended
    }

    func onTokens(tokens: AccountTokens) {
        store.update(accessToken: tokens.accessToken, refreshToken: tokens.refreshToken)
    }

    func onSignedOut() {
        ended()
    }
}

enum HalterioEdge {
    /// Halterio's edge (`apps/halterio/src/lib.rs`, `DEFAULT_EDGE_URL`).
    static let production = "https://api.halterio.com"

    /// The edge this run talks to. Debug builds take `-edgeURL <url>` for a
    /// local or staging edge; a release build only ever signs in to
    /// Halterio's own.
    static var url: String {
        #if DEBUG
        if let url = UserDefaults.standard.string(forKey: "edgeURL"), !url.isEmpty { return url }
        #endif
        return production
    }

    /// `-devAccount user@org` (debug builds): an account on a local edge in
    /// dev auth, for the test rig (`scripts/web/dev-rig.sh`). No sign-in and
    /// nothing stored.
    static var devAccount: (user: String, org: String)? {
        #if DEBUG
        if let bearer = UserDefaults.standard.string(forKey: "devAccount"), let at = bearer.firstIndex(of: "@") {
            return (String(bearer[..<at]), String(bearer[bearer.index(after: at)...]))
        }
        #endif
        return nil
    }
}
