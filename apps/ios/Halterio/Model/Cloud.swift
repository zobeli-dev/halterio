import Foundation

// Cloud on the phone through a paired computer (MC1, docs/design/mobile-app.md
// §4.5a): the computer lists the account's Cloud computers, starts and stops
// them, and places Cloud sessions, all checked against this phone's `cloud`
// scope there. The words and rules both phone apps share come from
// `crates/mobile-link` (`cloudComputerStatus`, `pickCloudComputer`,
// `cloudRefusal`, `cloudUnavailableText`).

/// One of the account's Cloud computers, as a paired computer lists it
/// (`CloudComputers`).
struct CloudComputer: Sendable, Hashable, Identifiable {
    /// `cc-…`, what `CloudComputerStart` / `Stop` take.
    var id: String
    /// Its engine's device id: what its sessions' rows and calls name. nil
    /// until the computer is paired with it.
    var deviceID: String?
    /// "Cloud computer", "Cloud computer 2", …
    var name: String
    /// `default`, `large`, `xlarge`.
    var machine: String
    /// `ready`, `stopped`, `starting`, `stopping`, `updating`, `provisioning`,
    /// `deleting`, `error`.
    var state: String
    var failedAction: String?

    var status: CloudComputerStatus { cloudComputerStatus(state: state, failedAction: failedAction) }

    /// "Large" for the bigger sizes; the default size says nothing.
    var sizeLabel: String? {
        switch machine {
        case "large": "Large"
        case "xlarge": "Extra large"
        default: nil
        }
    }
}

/// What a paired computer can do with Cloud for this phone.
enum CloudAccess: Sendable, Hashable {
    /// Not asked yet, or the computer is offline.
    case unknown
    /// The phone may use Cloud through it (it holds `cloud`, the computer is
    /// signed in and has at least one Cloud computer).
    case available
    case unavailable(CloudUnavailable)

    var isAvailable: Bool { self == .available }

    /// A refusal that stays as long as the link does: no `cloud` scope, or a
    /// Halterio from before it. Granting the scope or updating the computer
    /// closes the link.
    var isFinalRefusal: Bool {
        self == .unavailable(.missingScope) || self == .unavailable(.hostTooOld)
    }

    var reason: CloudUnavailable? {
        if case let .unavailable(reason) = self { return reason }
        return nil
    }
}

/// A paired computer's Cloud, as last asked.
struct CloudState: Sendable, Hashable {
    var access: CloudAccess = .unknown
    var computers: [CloudComputer] = []

    /// What stands after the computer refused to list them. One that couldn't
    /// say (Halterio in trouble for a moment) leaves what was known.
    func refused(_ reason: CloudUnavailable) -> CloudState {
        reason == .other && access != .unknown ? self : CloudState(access: .unavailable(reason))
    }
}

enum CloudAction: Sendable {
    case start, stop
}

extension Workspace {
    /// Paired computer `hostID`'s Cloud.
    func cloud(_ hostID: String) -> CloudState { cloudStates[hostID] ?? CloudState() }

    /// The Cloud computer a session runs on, when it runs on one.
    func cloudComputer(of thread: ThreadSummary) -> CloudComputer? {
        guard let device = thread.computerID else { return nil }
        return cloud(thread.hostID).computers.first { $0.deviceID == device }
    }

    /// Where a session runs, for its row and header: the Cloud computer's
    /// (or WSL distro's) name, else the paired computer's.
    func placeName(of thread: ThreadSummary) -> String? {
        if let computer = cloudComputer(of: thread) { return computer.name }
        if thread.computerID != nil { return thread.computerName }
        return host(thread.hostID)?.name
    }

    /// The Cloud computer's name when the session runs on one, which its row
    /// marks with the cloud; nil on the paired computer or a WSL distro.
    func cloudPlaceName(of thread: ThreadSummary) -> String? {
        thread.onCloudComputer ? placeName(of: thread) : nil
    }

    /// The line where Cloud would be, when it can't be offered through
    /// `host` (nil when it can).
    func cloudUnavailableLine(_ host: Host?) -> String? {
        guard let line = cloudUnavailableLine(through: host) else { return nil }
        // Whatever the computer says, there is nothing to put right on it.
        return cloudNotOffered ? cloudNotOfferedText() : line
    }

    private func cloudUnavailableLine(through host: Host?) -> String? {
        guard let host else {
            return cloudUnavailableText(reason: .noComputerOnline, computer: "", phone: phoneName)
        }
        guard host.link.isOnline else {
            if hosts.contains(where: { $0.link.isOnline && cloud($0.id).access.isAvailable }) { return nil }
            return cloudUnavailableText(reason: .noComputerOnline, computer: host.name, phone: phoneName)
        }
        switch cloud(host.id).access {
        case .available: return nil
        case .unknown: return "Asking \(host.name) about Cloud…"
        case let .unavailable(reason): return cloudUnavailableText(reason: reason, computer: host.name, phone: phoneName)
        }
    }

    /// The Cloud computer a new Cloud session on `hostID` goes to unless the
    /// person picks one: the desktop's rule (HC11).
    func defaultCloudComputer(hostID: String, project: Project?) -> CloudComputer? {
        let computers = cloud(hostID).computers.filter { $0.deviceID != nil && $0.state != "deleting" }
        let candidates = computers.map { computer in
            let sessions = threads.filter { $0.computerID == computer.deviceID }
            return CloudComputerCandidate(
                deviceId: computer.deviceID!,
                name: computer.name,
                online: computer.status.running,
                running: UInt32(sessions.filter { $0.indicator == .working }.count),
                lastUsedMs: sessions.map(\.updatedAt).max().map { Int64($0.timeIntervalSince1970 * 1000) },
                hasRepo: project.map { project in sessions.contains { $0.project.name == project.name } } ?? false
            )
        }
        guard let device = pickCloudComputer(candidates: candidates, named: nil) else { return nil }
        return computers.first { $0.deviceID == device }
    }

    // MARK: Actions

    /// Ask `hostID` for its Cloud computers again.
    func refreshCloud(_ hostID: String) async {
        await backend?.refreshCloud(hostID: hostID, in: self)
    }

    /// Start or stop a Cloud computer through paired computer `hostID`.
    func cloudComputer(_ action: CloudAction, _ computerID: String, hostID: String) async {
        guard let backend else { return }
        // Show the step at once; the computer's answer replaces it.
        if var state = cloudStates[hostID], let index = state.computers.firstIndex(where: { $0.id == computerID }) {
            state.computers[index].state = action == .start ? "starting" : "stopping"
            state.computers[index].failedAction = nil
            cloudStates[hostID] = state
        }
        do {
            try await backend.cloudComputer(action, computerID: computerID, hostID: hostID, in: self)
            cloudErrors[computerID] = nil
        } catch {
            cloudErrors[computerID] = action == .start ? "Couldn’t start it. Try again in a moment." : "Couldn’t stop it. Try again in a moment."
        }
        await refreshCloud(hostID)
    }

    /// A new session on a Cloud computer through `hostID` (`computerID`: the
    /// Cloud computer's device id, nil for the default).
    @discardableResult
    func createCloudThread(
        hostID: String,
        project: Project?,
        branch: String,
        computerID: String?,
        model: ModelChoice,
        access: AccessMode,
        prompt: String,
        attachments: [ComposerAttachment] = []
    ) -> String {
        guard let backend else { return "" }
        return backend.createCloudThread(
            hostID: hostID, project: project, branch: branch, computerID: computerID,
            model: model, access: access, prompt: prompt, attachments: attachments, in: self
        )
    }
}
