import SwiftUI
import UIKit

/// The lock screen and the app switcher's cover, in a window of its own above
/// the app's, so it also covers sheets, full-screen covers and alerts. While
/// locked, the app's own window is hidden too: nothing of it is drawn,
/// snapshotted or read by VoiceOver, and its views (drafts, open screens)
/// stay as they were for after the unlock.
@MainActor
final class LockCoverWindow {
    private unowned let lock: AppLock
    private var window: UIWindow?

    init(lock: AppLock) {
        self.lock = lock
    }

    func update() {
        guard let scene = Self.scene() else { return }
        let covered = lock.showsCover
        let locked = lock.isLocked
        // The app's own (not the keyboard's, which sit higher).
        let appWindows = scene.windows.filter { !($0 is LockWindow) && $0.windowLevel == .normal }
        if covered {
            let window = window ?? make(scene)
            window.isHidden = false
            if locked { window.makeKey() }
        }
        for app in appWindows {
            if locked, !app.isHidden { app.endEditing(true) }
            app.isHidden = locked
            app.accessibilityElementsHidden = covered
        }
        if !covered, let window, !window.isHidden {
            window.isHidden = true
            appWindows.first?.makeKey()
        }
    }

    private func make(_ scene: UIWindowScene) -> UIWindow {
        let window = LockWindow(windowScene: scene)
        window.windowLevel = .alert + 1
        window.backgroundColor = UIColor(Palette.canvas)
        let root = LockScreen()
            .environment(lock)
            .environment(lock.wallpaper ?? WallpaperStore(directory: WallpaperStore.appSupportDirectory()))
            .preferredColorScheme(.dark)
        let host = UIHostingController(rootView: root)
        host.view.backgroundColor = UIColor(Palette.canvas)
        host.view.accessibilityViewIsModal = true
        window.rootViewController = host
        window.isHidden = true
        self.window = window
        return window
    }

    private static func scene() -> UIWindowScene? {
        let scenes = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }
        return scenes.first { $0.activationState == .foregroundActive } ?? scenes.first
    }
}

/// Told apart from the app's windows.
private final class LockWindow: UIWindow {}
