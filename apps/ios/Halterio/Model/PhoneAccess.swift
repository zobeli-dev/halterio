/// A reply without this field comes from an older computer. An empty
/// array is an explicit grant of no permissions.
struct WirePhoneAccess: Decodable, Sendable {
    let grantedScopes: [String]?
}

/// What this connection allows and where that information came from.
/// A saved pairing applies only when we use that pairing, never over the relay.
struct PhoneAccess {
    enum Source: Sendable, Hashable { case reported, pairing, accountDefault }
    static let accountDefaults: [Scope] = [.observe, .drive, .review, .cloud]

    let source: Source
    let scopes: [Scope]

    init(granted: [String]?, pairing: [String]?, signedIn: Bool, cloudComputer: Bool, cloud: CloudAccess) {
        source = granted != nil ? .reported : pairing != nil ? .pairing : .accountDefault
        let names = granted ?? pairing ?? (signedIn ? Self.accountDefaults.map(\.rawValue) : [])
        scopes = Scope.allCases.filter { scope in
            if scope == .cloud {
                guard signedIn, !cloudComputer else { return false }
                if granted == nil, let allowed = cloud.permission { return allowed }
            }
            return names.contains(scope.rawValue)
        }
    }
}

private extension CloudAccess {
    /// A computer that reached the account check already allowed Cloud.
    var permission: Bool? {
        switch self {
        case .available, .unavailable(.notSignedIn), .unavailable(.noCloudComputer): true
        case .unavailable(.missingScope), .unavailable(.hostTooOld): false
        case .unknown, .unavailable: nil
        }
    }
}

extension Workspace {
    /// Even a computer too old to list every grant may have answered one
    /// directly. Show that answer in the row and use it in the picker.
    func phoneAccess(to scope: Scope, on host: Host) -> (allowed: Bool, source: PhoneAccess.Source) {
        if host.accessSource != .reported, host.link.isOnline {
            if scope == .workspace, let allowed = projectAccess[host.id] { return (allowed, .reported) }
            if scope == .cloud, signedIn, !host.isCloudComputer, let allowed = cloud(host.id).access.permission {
                return (allowed, .reported)
            }
        }
        return (host.scopes.contains(scope), host.accessSource)
    }
}
