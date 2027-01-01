import Foundation
import Network

/// Whether what the system reports is another network than before.
struct NetworkChanges {
    private var current: String?
    private var wasOffline = false

    /// `network` names the one in use, nil when there is none. The first one
    /// isn't a change; the same one again after none is.
    mutating func isChange(to network: String?) -> Bool {
        guard let network else {
            wasOffline = true
            return false
        }
        defer { current = network; wasOffline = false }
        return wasOffline || (current != nil && current != network)
    }
}

/// Calls back on the main actor when the phone moves to another network, or
/// gets one back.
@MainActor
final class NetworkWatch {
    private let monitor = NWPathMonitor()
    private var changes = NetworkChanges()

    init(onChange: @escaping @MainActor () -> Void) {
        monitor.pathUpdateHandler = { [weak self] path in
            let network = path.status == .satisfied ? Self.name(path) : nil
            Task { @MainActor in
                if self?.changes.isChange(to: network) == true { onChange() }
            }
        }
        monitor.start(queue: DispatchQueue(label: "halterio.network"))
    }

    deinit { monitor.cancel() }

    /// The interface in use and its IPv4 routers, which tell two Wi-Fi
    /// networks apart. Not the IPv6 ones: they come and go on one network.
    private nonisolated static func name(_ path: NWPath) -> String {
        let routers = path.gateways.compactMap { gateway -> String? in
            guard case let .hostPort(.ipv4(address), _) = gateway else { return nil }
            return "\(address)"
        }
        return ([path.availableInterfaces.first?.name ?? ""] + routers.sorted()).joined(separator: " ")
    }
}
