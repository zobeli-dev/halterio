import SwiftUI
import UIKit

@main
struct HalterioApp: App {
    @State private var app: AppModel
    @State private var notifier: Notifier

    init() {
        let defaults = UserDefaults.standard
        let wallpaper = WallpaperStore(directory: WallpaperStore.appSupportDirectory())
        // Paired computers by default; the scripted demo for captures and tests
        // (`-screen …`) or when asked for (`-demo YES`).
        let app: AppModel
        let demo = defaults.string(forKey: "screen") != nil || defaults.bool(forKey: "demo")
        if demo {
            let speed = defaults.object(forKey: "demoSpeed") == nil ? 1 : defaults.double(forKey: "demoSpeed")
            // `-demoAccount YES`, or a screen that shows the account or
            // Cloud, which comes with it. The `cloud…` screens show Cloud
            // through a computer that relays it.
            let screen = defaults.string(forKey: "screen") ?? ""
            // `voice` lists the account's computers too.
            let signedIn = defaults.bool(forKey: "demoAccount") || screen.hasPrefix("account") || screen.hasPrefix("cloud")
                || screen == "voice" || screen.hasPrefix("sandbox")
                // The project screen's GitHub rows are the account's.
                || ["projectPickerCloud", "projectGithub", "projectClone", "addProject"].contains(screen)
            // The `wsl…` screens add a Windows computer with a WSL distro (W7c).
            let workspace = DemoBackend.makeWorkspace(
                speed: speed, signedIn: signedIn, reachesCloud: !screen.hasPrefix("cloud"),
                wslDistro: screen.hasPrefix("wsl") || screen == "projectPickerWsl",
                // `-demoProvider none|reconnect|refused|several|sandboxes|unoffered|old`.
                providers: defaults.string(forKey: "demoProvider").flatMap(DemoProviders.State.init) ?? AppModel.demoProviders(screen),
                // `-demoUse warning|max|never|old`: how agents use Cloud.
                use: defaults.string(forKey: "demoUse").flatMap(DemoCloudUse.State.init) ?? AppModel.demoUse(screen)
            )
            app = AppModel(
                workspace: workspace, wallpaper: wallpaper,
                account: AccountModel(demo: signedIn ? DemoData.account : nil),
                lock: .demo(screen: screen)
            )
        } else {
            let (workspace, live) = LiveBackend.makeWorkspace()
            app = AppModel(workspace: workspace, wallpaper: wallpaper, live: live, lock: AppLock())
        }
        app.applyLaunchArguments()
        _app = State(initialValue: app)
        let notifier = Notifier(settings: demo ? Self.demoNotificationSettings(defaults) : NotificationSettings())
        notifier.attach(to: app)
        app.account.onJoinRequest = { [weak notifier] request in
            Task { await notifier?.postJoinRequest(request) }
        }
        if demo { notifier.applyDemo(screen: defaults.string(forKey: "screen")) }
        _notifier = State(initialValue: notifier)
        Self.styleNavigationBars()
    }

    @Environment(\.scenePhase) private var scenePhase

    var body: some Scene {
        WindowGroup {
            RootView()
                .environment(app)
                .environment(app.workspace)
                .environment(app.wallpaper)
                .environment(app.account)
                .environment(notifier.settings)
                .environment(app.lock)
                .preferredColorScheme(.dark)
                .tint(Palette.text)
        }
        .onChange(of: scenePhase) { _, phase in
            // First: the cover goes up before anything else runs.
            app.lock.scenePhaseChanged(phase)
            notifier.scenePhaseChanged(active: phase == .active, background: phase == .background)
            if phase == .active {
                app.live?.reconnectNow()
                Task { await app.live?.refreshAccount() }
            }
        }
    }

    /// The demo's switches live apart from the real ones and start over at
    /// each launch: Needs you and Finished on, one computer off, and iOS's
    /// answer as `-notificationPermission` says (allowed unless `denied`).
    private static func demoNotificationSettings(_ defaults: UserDefaults) -> NotificationSettings {
        let suite = "com.halterio.demo-notifications"
        UserDefaults().removePersistentDomain(forName: suite)
        let store = UserDefaults(suiteName: suite) ?? .standard
        store.set([NotificationCategory.needsYou.rawValue, NotificationCategory.finished.rawValue], forKey: "notifications.categories")
        store.set(["build-box"], forKey: "notifications.mutedComputers")
        let denied = defaults.string(forKey: "notificationPermission") == "denied" || defaults.string(forKey: "screen") == "notificationsDenied"
        // The sample notifications need iOS's real answer.
        let sample = defaults.string(forKey: "screen") == "notificationSample"
        return NotificationSettings(defaults: store, permission: sample ? nil : denied ? .denied : .allowed)
    }

    /// Transparent bars with Hanken Grotesk titles: content scrolls under them, and the
    /// screens draw their own matte surfaces.
    private static func styleNavigationBars() {
        let appearance = UINavigationBarAppearance()
        appearance.configureWithTransparentBackground()
        let title = UIFont(name: Font.uiName(.semibold), size: 16) ?? .systemFont(ofSize: 16, weight: .semibold)
        appearance.titleTextAttributes = [.font: title, .foregroundColor: UIColor(Palette.text)]
        let back = UIBarButtonItemAppearance()
        back.normal.titleTextAttributes = [.font: UIFont(name: Font.uiName(.medium), size: 16) ?? .systemFont(ofSize: 16)]
        appearance.backButtonAppearance = back
        UINavigationBar.appearance().standardAppearance = appearance
        UINavigationBar.appearance().scrollEdgeAppearance = appearance
        UINavigationBar.appearance().compactAppearance = appearance
    }
}
