import Foundation

/// A device waiting to join the Halterio account (docs/design/one-connection-model.md §6).
struct JoinRequest: Equatable, Identifiable, Sendable {
    var id: String
    var name: String
    /// `computer`, `phone`, `browser` or `cloud`.
    var kind: String
    var platform: String
    /// The code the device shows on its own screen.
    var code: String

    /// "Pixel 9 wants to join your account".
    var title: String {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        return "\(trimmed.isEmpty ? "A device" : trimmed) wants to join your account"
    }

    /// "Phone", "Computer", "Browser", "Cloud computer".
    var kindLabel: String { deviceKindLabel(kind) }

    /// The name, or "A device" when it has none.
    var displayName: String {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        return trimmed.isEmpty ? "A device" : trimmed
    }

    /// "Computer · macOS".
    var detail: String { [kindLabel, platformLabel(platform)].filter { !$0.isEmpty }.joined(separator: " · ") }
}

/// A device signed in to the account (the account directory), for
/// Settings → Account → Devices and the waiting card's "approve it on …".
struct AccountMember: Equatable, Identifiable, Sendable {
    enum Status: Equatable, Sendable {
        /// The lock approves it.
        case approved
        /// The lock is on and it isn't approved yet.
        case waiting
        /// The lock is off: any signed-in device joins.
        case open
    }

    var id: String
    var name: String
    var kind: String
    var platform: String
    var isThisDevice = false
    var status = Status.open
    /// A computer known not to be connected to the account now: it can't show
    /// a join request.
    var offline = false

    var displayName: String {
        let trimmed = name.trimmingCharacters(in: .whitespaces)
        if !trimmed.isEmpty { return trimmed }
        return switch kind {
        case "phone": "A phone"
        case "browser": "A browser"
        case "cloud": "A Cloud computer"
        default: "A computer"
        }
    }

    /// "Computer · macOS".
    var detail: String { [deviceKindLabel(kind), platformLabel(platform)].filter { !$0.isEmpty }.joined(separator: " · ") }
}

/// "Phone", "Computer", "Browser", "Cloud computer".
func deviceKindLabel(_ kind: String) -> String {
    switch kind {
    case "phone": "Phone"
    case "browser": "Browser"
    case "cloud": "Cloud computer"
    default: "Computer"
    }
}

/// The SF Symbol for a device kind.
func deviceKindSymbol(_ kind: String) -> String {
    switch kind {
    case "phone": "iphone"
    case "browser": "globe"
    case "cloud": "cloud"
    default: "laptopcomputer"
    }
}

/// "macos" → "macOS"; unknown names keep their own spelling.
func platformLabel(_ platform: String) -> String {
    switch platform.lowercased() {
    case "": ""
    case "macos", "darwin": "macOS"
    case "ios": "iOS"
    case "android": "Android"
    case "windows": "Windows"
    case "linux": "Linux"
    case "web": "Web"
    default: platform
    }
}

/// "4821-0937-5512-6630" → ["4821", "0937", "5512", "6630"], for showing a
/// join code in groups; any other shape stays one group.
func joinCodeGroups(_ code: String) -> [String] {
    let groups = code.split(separator: "-").map(String.init)
    return groups.count > 1 ? groups : [code]
}

/// Where a waiting device can be approved: "MacBook Pro", "MacBook Pro or
/// Pixel 9", "MacBook Pro, Pixel 9 or Chrome"; at most three, then "or
/// another of your devices". Nil with none (the recovery code is the way in).
func approverNames(_ approvers: [AccountMember]) -> String? {
    var names: [String] = []
    for device in approvers where !names.contains(device.displayName) {
        names.append(device.displayName)
    }
    switch names.count {
    case 0: return nil
    case 1: return names[0]
    case 2, 3: return names.dropLast().joined(separator: ", ") + " or " + names.last!
    default: return names.prefix(3).joined(separator: ", ") + " or another of your devices"
    }
}

/// What the waiting card says: where to approve this phone; with only
/// computers that aren't connected, that they have to be first; with no device
/// left that can, the recovery code. Whether a connected device shows the
/// request can't be known here, so it says what to do when it doesn't. The
/// desktop says the same (`waiting_copy`).
func waitingCopy(_ approvers: [AccountMember]) -> String {
    if let names = approverNames(approvers.filter { !$0.offline }) {
        return "Open Halterio on \(names) and approve this phone under Account lock. Check that it shows this code. "
            + "If nothing is waiting there, restart Halterio on it. If you’d rather not approve new devices, turn account lock off there instead."
    }
    if let names = approverNames(approvers) {
        return "\(names) can approve this phone, but Halterio isn’t connected there now. Open it there, or restart it if it’s already open, "
            + "then approve this phone under Account lock. Check that it shows this code."
    }
    return "None of your devices that could approve this phone is signed in. Use your recovery code."
}

/// The account lock as this phone sees it (`AccountLock` from mobile-link).
struct AccountLockState: Equatable, Sendable {
    var available = false
    var enabled = false
    var approved = false
    var joinCode: String?
    var pending: [JoinRequest] = []
    var hasRecoveryCode = false
    var devices = 0
    /// Every device listed now: this phone first, then approved, then waiting.
    var members: [AccountMember] = []
    /// While on: the other approved devices that can approve one.
    var approvers: [AccountMember] = []
    /// A lock turned on by a device this phone didn't know (F3-4).
    var confirm: LockConfirmCard?

    /// What needs the person now, for the Settings tab's badge: devices
    /// waiting for this phone's approval, or this phone's own wait.
    var attentionCount: Int {
        switch card {
        case let .on(requests): requests.count
        case .waiting, .confirm: 1
        case .hidden, .off: 0
        }
    }

    /// How many devices the badge counts.
    var deviceCount: Int { members.isEmpty ? devices : members.count }

    /// What Settings shows.
    enum Card: Equatable {
        case hidden
        /// Off until the person turns it on: signing in is enough to join.
        case off
        /// On, and this phone waits for an approval.
        case waiting(code: String)
        /// On and approved: the devices that wait (maybe none).
        case on(requests: [JoinRequest])
        /// The account lists a lock this phone holds back until the person
        /// accepts it (F3-4).
        case confirm(LockConfirmCard)
    }

    var card: Card {
        guard available else { return .hidden }
        if !enabled {
            if let confirm { return .confirm(confirm) }
            return .off
        }
        if !approved { return .waiting(code: joinCode ?? "") }
        return .on(requests: pending)
    }
}

/// Which join requests have had a notification, so each gets one.
struct JoinAlerts: Equatable {
    private(set) var seen: Set<String> = []

    /// The requests in `state` that haven't been announced, now marked.
    /// Only an approved phone announces: a waiting one can't approve.
    mutating func take(_ state: AccountLockState) -> [JoinRequest] {
        guard state.enabled, state.approved else { return [] }
        let fresh = state.pending.filter { !seen.contains("\($0.id):\($0.code)") }
        for request in fresh { seen.insert("\(request.id):\(request.code)") }
        return fresh
    }
}

/// What turning the lock off does, said before it does it.
let accountLockOffCopy = "Any device you sign in on joins your account at once, also the ones waiting now. Your computers still tell you when one joins."

/// "Account lock was turned on from …" (F3-4): the copy comes from
/// mobile-link, the desktop's words.
struct LockConfirmCard: Equatable, Sendable {
    var sig: String
    var title: String
    var body: String
}
