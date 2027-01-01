import Foundation

extension SavedSessions {
    /// This phone's: readable only while it is unlocked, and in no backup.
    static func onThisPhone() -> SavedSessions? {
        var directory = URL.applicationSupportDirectory.appending(path: "Saved", directoryHint: .isDirectory)
        do {
            // Files made in it take its protection.
            try FileManager.default.createDirectory(
                at: directory, withIntermediateDirectories: true, attributes: [.protectionKey: FileProtectionType.complete]
            )
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try directory.setResourceValues(values)
        } catch {
            NSLog("Halterio: no folder for saved sessions: \(error)")
            return nil
        }
        return SavedSessions(directory: directory.path(percentEncoded: false))
    }
}
