import ActivityKit
import Foundation
import Observation
import UIKit
import UserNotifications

/// Settings → Notifications: the switches, kept on this phone, and what iOS
/// allows. Notifications start off; the first switch turned on asks iOS
/// (never at launch).
@MainActor
@Observable
final class NotificationSettings {
    enum Permission: Sendable, Equatable {
        case notDetermined
        case denied
        case allowed
    }

    private(set) var preferences: NotificationPreferences
    private(set) var liveActivity: Bool
    private(set) var permission: Permission = .notDetermined
    /// Live Activities allowed for Halterio (iOS Settings → Halterio).
    private(set) var activitiesAllowed = true

    @ObservationIgnored private let defaults: UserDefaults
    /// The demo shows the page with a permission it was told, not the real one.
    @ObservationIgnored private let fixedPermission: Permission?

    private enum Key {
        static let categories = "notifications.categories"
        static let muted = "notifications.mutedComputers"
        static let liveActivity = "notifications.liveActivity"
    }

    init(defaults: UserDefaults = .standard, permission: Permission? = nil) {
        self.defaults = defaults
        fixedPermission = permission
        let categories = (defaults.stringArray(forKey: Key.categories) ?? []).compactMap(NotificationCategory.init(rawValue:))
        preferences = NotificationPreferences(
            categories: Set(categories),
            mutedComputers: Set(defaults.stringArray(forKey: Key.muted) ?? [])
        )
        liveActivity = defaults.object(forKey: Key.liveActivity) as? Bool ?? true
        if let permission { self.permission = permission }
    }

    /// Whether `category` notifies: switched on and allowed by iOS.
    func isOn(_ category: NotificationCategory) -> Bool {
        permission != .denied && preferences.categories.contains(category)
    }

    func isOn(computer hostID: String) -> Bool { !preferences.mutedComputers.contains(hostID) }

    /// What the notifier applies: nothing while iOS says no.
    var effective: NotificationPreferences {
        permission == .allowed ? preferences : NotificationPreferences()
    }

    func set(_ category: NotificationCategory, _ on: Bool) async {
        if on, !(await askIfNeeded()) { return }
        if on { preferences.categories.insert(category) } else { preferences.categories.remove(category) }
        save()
    }

    func set(computer hostID: String, _ on: Bool) async {
        if on { _ = await askIfNeeded() }
        if on { preferences.mutedComputers.remove(hostID) } else { preferences.mutedComputers.insert(hostID) }
        save()
    }

    func setLiveActivity(_ on: Bool) {
        liveActivity = on
        defaults.set(on, forKey: Key.liveActivity)
    }

    /// Read what iOS allows now (launch, and back from iOS Settings).
    func refresh() async {
        activitiesAllowed = ActivityAuthorizationInfo().areActivitiesEnabled
        if fixedPermission != nil { return }
        let settings = await UNUserNotificationCenter.current().notificationSettings()
        permission = Self.permission(settings.authorizationStatus)
    }

    /// iOS Settings → Halterio → Notifications.
    func openSystemSettings() {
        let url = URL(string: UIApplication.openNotificationSettingsURLString) ?? URL(string: UIApplication.openSettingsURLString)
        if let url { UIApplication.shared.open(url) }
    }

    /// Asks iOS the first time; true when notifications may be shown.
    private func askIfNeeded() async -> Bool {
        if fixedPermission != nil {
            if permission == .notDetermined { permission = .allowed }
            return permission == .allowed
        }
        await refresh()
        if permission == .notDetermined {
            let granted = (try? await UNUserNotificationCenter.current().requestAuthorization(options: [.alert, .sound, .badge])) ?? false
            permission = granted ? .allowed : .denied
        }
        return permission == .allowed
    }

    private func save() {
        defaults.set(preferences.categories.map(\.rawValue).sorted(), forKey: Key.categories)
        defaults.set(preferences.mutedComputers.sorted(), forKey: Key.muted)
    }

    nonisolated static func permission(_ status: UNAuthorizationStatus) -> Permission {
        switch status {
        case .notDetermined: .notDetermined
        case .denied: .denied
        default: .allowed
        }
    }
}
