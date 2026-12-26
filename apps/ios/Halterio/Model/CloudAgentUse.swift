import Foundation

// How agents use Cloud (docs/design/cloud-providers.md §5): the most machines
// agents may run, when to warn, and when idle machines stop. Halterio keeps it
// for the account, so a change here holds in every app. The words and choices
// come from `crates/mobile-link` (`cloudUsePage`), the same for both apps.

/// What was changed on this phone and isn't answered yet.
struct CloudUseEdits: Hashable, Sendable {
    /// Shown at once, put back when Halterio says no.
    var unsaved: [CloudUseSetting: UInt32?] = [:]
    /// Of those, the ones not sent yet.
    var queued: [CloudUseSetting] = []
    var saving = false
    /// What the last change said went wrong.
    var error: String?
}

extension Workspace {
    /// How agents use Cloud as it is shown: Halterio's answer, with what was
    /// changed here. nil without Cloud and on an edge from before the setting,
    /// which has limits instead.
    var cloudUse: CloudAgentUse? {
        guard let cloud = accountCloud, cloud.available, let use = cloud.agentUse else { return nil }
        return cloudUseEdits.unsaved.reduce(use) { cloudUseWith(set: $0, setting: $1.key, value: $1.value) }
    }

    /// Change one thing (nil: no maximum, or never). One call at a time, so
    /// the last change made is the one kept.
    @discardableResult
    func setCloudUse(_ setting: CloudUseSetting, _ value: UInt32?) -> Task<Void, Never>? {
        guard let backend, let shown = cloudUse, cloudUseWith(set: shown, setting: setting, value: value) != shown else { return nil }
        cloudUseEdits.unsaved.updateValue(value, forKey: setting)
        cloudUseEdits.queued.removeAll { $0 == setting }
        cloudUseEdits.queued.append(setting)
        cloudUseEdits.error = nil
        guard !cloudUseEdits.saving else { return nil }
        cloudUseEdits.saving = true
        return Task { await saveCloudUse(backend) }
    }

    private func saveCloudUse(_ backend: any WorkspaceBackend) async {
        while let setting = cloudUseEdits.queued.first, let was = accountCloud?.agentUse {
            cloudUseEdits.queued.removeFirst()
            let value = cloudUseEdits.unsaved[setting] ?? nil
            do {
                // Not assigned across the call: that would hold `accountCloud`
                // for writing until the answer, and any read meanwhile traps.
                let set = try await backend.setCloudUse(was, setting, value, in: self)
                accountCloud?.saved(set)
            } catch {
                // Signed out meanwhile: nothing to say it under.
                if accountCloud != nil { cloudUseEdits.error = error.localizedDescription }
            }
            // Changed again meanwhile: that one is still to be sent.
            if !cloudUseEdits.queued.contains(setting) { cloudUseEdits.unsaved.removeValue(forKey: setting) }
        }
        cloudUseEdits.saving = false
        // What runs, and the warning, by the new numbers.
        await refreshAccountCloud()
    }
}
