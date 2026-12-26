import Foundation

/// The demo account's cloud providers: the edge's own reply
/// (`Resources/Demo/cloud-providers.json`, shared with the Android demo),
/// changed in memory as the person connects and disconnects. An API key with
/// "bad" in it is turned down; a sign-in counts as done after a few asks.
@MainActor
final class DemoProviders {
    /// What the account has connected when the demo starts.
    enum State: String {
        /// Boat, with the demo's Cloud computers in it.
        case connected
        /// Nothing, and no Cloud computer yet.
        case none
        /// Boat no longer accepts the sign-in.
        case reconnect
        /// Boat won't start machines.
        case refused
        /// Three, so there is a choice of where new machines go.
        case several
        /// Daytona alone, which runs no Cloud computer.
        case sandboxes
        /// None is offered, and none connected.
        case unoffered
        /// An edge from before cloud providers.
        case old

        /// The account has no Cloud computer.
        var withoutComputers: Bool { [.none, .sandboxes, .unoffered].contains(self) }
    }

    private let state: State

    private var providers: [[String: Any]] = []
    /// Every connection the file has, by provider: one connected later is
    /// taken from here.
    private var known: [[String: Any]] = []
    private var connections: [[String: Any]] = []
    private var defaults: [String: String] = [:]
    /// Sign-ins under way: the provider, and how often each was asked about.
    private var flows: [String: (provider: String, asked: Int)] = [:]

    init(_ state: State) {
        self.state = state
        guard state != .old, state != .unoffered, let resource = Bundle.main.url(forResource: "cloud-providers", withExtension: "json"),
              let data = try? Data(contentsOf: resource),
              let reply = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else { return }
        providers = reply["providers"] as? [[String: Any]] ?? []
        known = reply["connections"] as? [[String: Any]] ?? []
        connections = switch state {
        case .none, .unoffered, .old: []
        case .several: known
        case .sandboxes: known.filter { $0["provider"] as? String == "daytona" }
        case .connected, .reconnect, .refused: Array(known.prefix(1))
        }
        if state == .reconnect { connections[0]["status"] = "needsReconnect" }
        if state == .refused { connections[0]["problem"] = "Boat has paused starts in this account. Boat’s own site says why." }
    }

    /// As mobile-link reads the edge's reply, with what is in Boat now: the
    /// demo's machines are all there.
    func read(_ workspace: Workspace) -> AccountProviders {
        guard state != .old else { return readAccountProviders(json: "{}") }
        let computers = workspace.accountCloud?.computers.count ?? 0
        let sandboxes = workspace.sandbox.account?.sandboxes.count ?? 0
        let counted = connections.map { connection in
            guard connection["provider"] as? String == "boat" else { return connection }
            return connection.merging(["computers": computers, "sandboxes": sandboxes]) { $1 }
        }
        let reply: [String: Any] = ["providers": providers, "connections": counted, "defaults": defaults]
        let json = (try? JSONSerialization.data(withJSONObject: reply)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
        return readAccountProviders(json: json)
    }

    func connect(_ provider: String, key: String) throws {
        guard !key.contains("bad") else {
            throw LiveError("\(name(provider)) doesn’t accept this API key. Check it, or make a new one.")
        }
        connect(provider, kind: "key")
    }

    func startSignIn(_ provider: String) -> CloudProviderSignIn {
        let id = "flow-demo-\(flows.count + 1)"
        flows[id] = (provider, 0)
        return CloudProviderSignIn(
            flowId: id, url: "https://example.com/", intervalSecs: 2,
            expiresAt: Int64(Date.now.addingTimeInterval(600).timeIntervalSince1970 * 1000)
        )
    }

    func step(_ signIn: CloudProviderSignIn) -> CloudProviderSignInStep {
        guard let flow = flows[signIn.flowId] else { return .failed(message: "This sign-in is over. Start again.") }
        flows[signIn.flowId]?.asked += 1
        guard flow.asked >= 2 else { return .waiting }
        connect(flow.provider, kind: "browser")
        return .connected
    }

    func setPlace(_ what: CloudMachineUse, connectionID: String) {
        defaults[what == .computers ? "computers" : "sandboxes"] = connectionID
    }

    func disconnect(_ connection: CloudConnection) {
        connections.removeAll { $0["provider"] as? String == connection.provider }
        defaults = defaults.filter { $0.value != connection.id }
    }

    private func connect(_ provider: String, kind: String) {
        let fresh: [String: Any] = (known.first { $0["provider"] as? String == provider } ?? [
            "id": "cx-demo-\(provider)", "provider": provider, "account": "dani@halterio-demo.dev",
            "status": "connected", "computers": 0, "sandboxes": 0,
        ]).merging(["kind": kind]) { $1 }
        if let index = connections.firstIndex(where: { $0["provider"] as? String == provider }) {
            connections[index] = fresh
        } else {
            connections.append(fresh)
        }
    }

    private func name(_ provider: String) -> String {
        providers.first { $0["id"] as? String == provider }?["name"] as? String ?? provider
    }
}
