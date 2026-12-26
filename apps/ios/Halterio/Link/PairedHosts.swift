import Foundation
import Security

/// This phone's Direct Link identity: a 32-byte X25519 private key in the
/// Keychain, this device only, never synced or backed up (mobile-app.md §6.3),
/// and next to it the 32-byte seed of its Ed25519 signing key, kept the same
/// way, which proves its keys to the account device directory
/// (one-connection-model.md §3).
enum LinkIdentity {
    private static let service = "dev.halterio.link"
    private static let account = "identity"
    private static let signingAccount = "signing"

    static func privateKey() throws -> Data {
        try key(account)
    }

    static func signingSeed() throws -> Data {
        try key(signingAccount)
    }

    private static func key(_ account: String) throws -> Data {
        if let existing = try load(account) { return existing }
        var bytes = Data(count: 32)
        let status = bytes.withUnsafeMutableBytes { SecRandomCopyBytes(kSecRandomDefault, 32, $0.baseAddress!) }
        guard status == errSecSuccess else { throw KeychainError(status: status) }
        try store(bytes, account)
        return bytes
    }

    /// A new key orphans every pairing; only for "Forget all computers". The
    /// signing key goes too: the account directory pins the pair.
    static func reset() {
        SecItemDelete(query(account) as CFDictionary)
        SecItemDelete(query(signingAccount) as CFDictionary)
    }

    private static func query(_ account: String) -> [String: Any] {
        [kSecClass as String: kSecClassGenericPassword, kSecAttrService as String: service, kSecAttrAccount as String: account]
    }

    private static func load(_ account: String) throws -> Data? {
        var query = query(account)
        query[kSecReturnData as String] = true
        query[kSecMatchLimit as String] = kSecMatchLimitOne
        var item: CFTypeRef?
        let status = SecItemCopyMatching(query as CFDictionary, &item)
        if status == errSecItemNotFound { return nil }
        guard status == errSecSuccess, let data = item as? Data, data.count == 32 else { throw KeychainError(status: status) }
        return data
    }

    private static func store(_ data: Data, _ account: String) throws {
        var query = query(account)
        query[kSecValueData as String] = data
        query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
        let status = SecItemAdd(query as CFDictionary, nil)
        guard status == errSecSuccess else { throw KeychainError(status: status) }
    }
}

struct KeychainError: LocalizedError {
    var status: OSStatus
    var errorDescription: String? { "The Keychain refused the request (\(status))." }
}

/// A computer this phone paired with: everything needed to resume. Host keys
/// and addresses aren't secret; they live in Application Support.
struct PairedHost: Codable, Hashable, Identifiable, Sendable {
    var id: String
    var name: String
    var hostKey: Data
    var fingerprint: String
    /// Candidates, most recently successful first.
    var addresses: [String]
    var scopes: [String]
    var pairedAt: Date
    /// Set when this is one of the account's Cloud computers, paired with
    /// through the edge (MC2): its id there (`cc-…`).
    var cloudComputerID: String? = nil

    mutating func promote(_ address: String) {
        addresses.removeAll { $0 == address }
        addresses.insert(address, at: 0)
    }
}

@MainActor
final class PairedHostStore {
    private(set) var hosts: [PairedHost]
    private let url: URL?

    init(directory: URL?) {
        url = directory?.appending(path: "paired-hosts.json")
        if let url, let data = try? Data(contentsOf: url), let hosts = try? JSONDecoder().decode([PairedHost].self, from: data) {
            self.hosts = hosts
        } else {
            hosts = []
        }
    }

    static func appSupportDirectory() -> URL {
        URL.applicationSupportDirectory.appending(path: "Link", directoryHint: .isDirectory)
    }

    /// Computers this phone has seen speak Direct Link through the account
    /// relay (WB-1): never dialed plaintext again, whatever the edge later
    /// says. Only ever added to.
    private(set) lazy var dlPins: Set<String> = {
        guard let url = pinsURL, let data = try? Data(contentsOf: url) else { return [] }
        return Set((try? JSONDecoder().decode([String].self, from: data)) ?? [])
    }()

    private var pinsURL: URL? { url?.deletingLastPathComponent().appending(path: "dl-pins.json") }

    func addDLPins(_ ids: [String]) {
        guard !dlPins.isSuperset(of: ids) else { return }
        dlPins.formUnion(ids)
        guard let url = pinsURL, let data = try? JSONEncoder().encode(dlPins.sorted()) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }

    /// The account lock as this phone pinned it (F3-4), as mobile-link
    /// writes it (`Account.accountLockPin()`). Empty until the first read.
    private(set) lazy var lockPin: String = {
        guard let url = lockPinURL, let data = try? Data(contentsOf: url) else { return "" }
        return String(decoding: data, as: UTF8.self)
    }()

    private var lockPinURL: URL? { url?.deletingLastPathComponent().appending(path: "account-lock-pin.json") }

    func saveLockPin(_ pin: String) {
        guard pin != lockPin else { return }
        lockPin = pin
        guard let url = lockPinURL else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? Data(pin.utf8).write(to: url, options: .atomic)
    }

    func upsert(_ host: PairedHost) {
        hosts.removeAll { $0.id == host.id }
        hosts.append(host)
        save()
    }

    func remove(_ id: String) {
        hosts.removeAll { $0.id == id }
        save()
    }

    func promote(_ address: String, for id: String) {
        guard let index = hosts.firstIndex(where: { $0.id == id }), hosts[index].addresses.first != address else { return }
        hosts[index].promote(address)
        save()
    }

    private func save() {
        guard let url, let data = try? JSONEncoder().encode(hosts) else { return }
        try? FileManager.default.createDirectory(at: url.deletingLastPathComponent(), withIntermediateDirectories: true)
        try? data.write(to: url, options: .atomic)
    }
}
