import Foundation

/// The demo's "How agents use Cloud": the setting, how many of the demo's
/// machines run (all of them in Boat), and Halterio's warning about them.
@MainActor
final class DemoCloudUse {
    /// How the account has it when the demo starts (`-demoUse`).
    enum State: String {
        /// The defaults.
        case usual
        /// Warns from 3 machines.
        case warning
        /// Agents run at most 3 at once.
        case max
        /// Idle machines are never stopped, and no warning.
        case never
        /// An edge from before the setting, with its limits.
        case old
    }

    /// nil at an older edge.
    private var setting: CloudAgentUse?

    init(_ state: State) {
        guard state != .old else { return }
        setting = CloudAgentUse(
            maxRunning: state == .max ? 3 : nil, warnAt: state == .never ? nil : state == .warning ? 3 : 8,
            computerIdleMinutes: state == .never ? nil : 30, sandboxIdleMinutes: state == .never ? nil : 15, deleteStoppedDays: 7,
            running: 0, warning: nil, note: nil
        )
    }

    func set(_ field: CloudUseSetting, _ value: UInt32?, in workspace: Workspace) -> CloudAgentUse? {
        setting = setting.map { cloudUseWith(set: $0, setting: field, value: value) }
        publish(workspace)
        return workspace.accountCloud?.agentUse
    }

    /// Say what runs now, as Halterio's lists do.
    func publish(_ workspace: Workspace) {
        guard workspace.accountCloud != nil else { return }
        let sandboxes = Self.running(workspace)
        let computers = workspace.accountCloud?.computers.filter { $0.status.running || $0.status.busy }.count ?? 0
        var now = setting
        now?.running = UInt32(sandboxes + computers)
        if let set = now, let at = set.warnAt, set.running >= at {
            now?.warning = "\(set.running) \(set.running == 1 ? "machine is" : "machines are") running in your Boat account. Boat bills you for \(set.running == 1 ? "it" : "each one")."
        }
        if let set = now {
            var note: [String] = []
            if set.computerIdleMinutes == nil || set.sandboxIdleMinutes == nil {
                note.append("Your Boat account stops every machine after a while. Halterio keeps putting that off, but can’t rule it out.")
            }
            if (set.deleteStoppedDays ?? .max) > 14 { note.append("Boat deletes a stopped machine after 14 days.") }
            if !note.isEmpty { now?.note = note.joined(separator: " ") }
        }
        workspace.accountCloud?.agentUse = now
        guard workspace.sandbox.account != nil else { return }
        workspace.sandbox.account?.agentUse = now
        workspace.sandbox.account?.running = UInt32(sandboxes)
        workspace.sandbox.account?.limit = now == nil ? DemoSandbox.limit : 1000
        workspace.sandbox.account?.sessionLimit = now == nil ? DemoSandbox.sessionLimit : 1000
    }

    /// Why agents' machines don't start: they run as many as the person lets
    /// them.
    func refusal(_ workspace: Workspace) -> String? {
        guard let most = setting?.maxRunning, Self.running(workspace) >= Int(most) else { return nil }
        return cloudAgentMaximumText(maximum: most)
    }

    private static func running(_ workspace: Workspace) -> Int {
        workspace.sandbox.account?.sandboxes.filter { ["ready", "starting", "provisioning"].contains($0.state) }.count ?? 0
    }
}
