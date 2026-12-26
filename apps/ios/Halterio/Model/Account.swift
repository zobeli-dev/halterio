import Foundation

// The Halterio account on the phone (docs/design/mobile-app.md §4.10). Signed
// in, the phone is one more device of the account: it lists the account's
// computers and reaches each through the account, and it manages Cloud
// computers through Halterio itself, with no computer in between.

/// Who is signed in, and to which workspace.
struct AccountInfo: Codable, Hashable, Sendable {
    var userID: String
    var email: String
    var name: String?
    var workspaceID: String
    var workspaceName: String

    /// What the account goes by on screen: the name, else the address.
    var label: String { name?.isEmpty == false ? name! : email }
}

/// A size a new Cloud computer may have at the cloud provider it goes to.
struct CloudMachine: Hashable, Sendable, Identifiable {
    /// `default`, `large`, `xlarge`.
    var id: String
    var vcpu: Int
    var memoryGb: Int

    var title: String {
        switch id {
        case "large": "Large"
        case "xlarge": "Extra large"
        default: "Standard"
        }
    }

    var detail: String { "\(vcpu) vCPU · \(memoryGb) GB" }
}

/// The account's Cloud computers, as Halterio lists them (MC2).
struct AccountCloud: Hashable, Sendable {
    /// False until the first answer, and when Cloud isn't offered to the
    /// account.
    var available = false
    var loaded = false
    var computers: [CloudComputer] = []
    /// How many Cloud computers an account may have, at an edge from before
    /// `agentUse`. 0: there is nothing to make one on.
    var limit = 0
    var machines: [CloudMachine] = []
    /// Computers the phone is pairing with now, by id.
    var connecting: Set<String> = []
    /// The cloud providers they are made at; nil until read.
    var providers: AccountProviders?
    /// How the person lets agents use Cloud, as Halterio keeps it. nil on an
    /// edge from before it, whose `limit` still counts.
    var agentUse: CloudAgentUse?
    /// Changes to it that Halterio kept. An answer asked for before the last
    /// one still has the old numbers.
    private(set) var useSaves = 0

    /// Halterio kept a change made here.
    mutating func saved(_ use: CloudAgentUse) {
        agentUse = use
        useSaves += 1
    }

    /// What an answer says of it, asked for when `useSaves` was `asked`. nil:
    /// an edge from before the setting.
    mutating func read(_ use: CloudAgentUse?, asked: Int) {
        if asked == useSaves, use != agentUse { agentUse = use }
    }

    var canAdd: Bool {
        let room = limit > 0 && (agentUse != nil || computers.count < limit)
        return available && room && (providers?.makesComputers ?? true)
    }
}

/// An agent's sign-in on a computer (`ListAgentAccounts`).
struct AgentAccountRow: Hashable, Sendable, Identifiable {
    var id: String
    var harness: Harness
    /// The account's address, or how it is signed in.
    var label: String
    var active: Bool
}

/// A sign-in under way on a computer (`StartAgentLogin`): the page to open,
/// then either a code from that page to paste back, or a code to type into
/// it.
struct AgentLogin: Hashable, Sendable {
    var id: String
    var url: String
    /// A device code to enter on the page (Codex); the computer finishes the
    /// sign-in by itself once it is entered.
    var userCode: String?

    /// The page shows a code to paste back into the app.
    var takesPastedCode: Bool { userCode == nil }
}

extension Workspace {
    /// Signed in to Halterio. Cloud is the account's: signed out, the phone
    /// only knows the computers it paired with, and shows no Cloud at all.
    var signedIn: Bool { accountCloud != nil }

    /// The Cloud computer a paired host is, when it is one the phone reaches
    /// itself.
    func accountComputer(_ host: Host) -> CloudComputer? {
        guard let id = host.cloudComputerID else { return nil }
        return accountCloud?.computers.first { $0.id == id }
    }

    /// The host the phone reaches a Cloud computer through, once it paired.
    func cloudHost(_ computerID: String) -> Host? {
        hosts.first { $0.cloudComputerID == computerID }
    }

    /// Computers listed on the Computers tab: a Cloud computer the phone
    /// reaches itself has its card in the Cloud section instead.
    var listedHosts: [Host] { hosts.filter { !$0.isCloudComputer } }

    // MARK: Actions

    func refreshAccountCloud() async {
        await backend?.refreshAccount(in: self)
    }

    /// Start or stop one of the account's Cloud computers.
    func accountCloudComputer(_ action: CloudAction, _ computerID: String) async {
        guard let backend else { return }
        if let index = accountCloud?.computers.firstIndex(where: { $0.id == computerID }) {
            accountCloud?.computers[index].state = action == .start ? "starting" : "stopping"
            accountCloud?.computers[index].failedAction = nil
        }
        do {
            try await backend.accountCloudComputer(action, computerID: computerID, in: self)
            cloudErrors[computerID] = nil
        } catch {
            cloudErrors[computerID] = error.localizedDescription
        }
        await refreshAccountCloud()
    }

    /// Add a Cloud computer of size `machine` (nil: the
    /// provider's smallest).
    /// Returns what went wrong, if anything.
    func addCloudComputer(machine: String?) async -> String? {
        guard let backend else { return nil }
        do {
            try await backend.addCloudComputer(machine: machine, in: self)
            await refreshAccountCloud()
            return nil
        } catch {
            return error.localizedDescription
        }
    }
}
