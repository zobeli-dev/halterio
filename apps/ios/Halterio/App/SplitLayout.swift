import CoreGraphics

/// iPad and other wide windows (docs/design/mobile-app.md §3): the tab's root
/// on the left, like the desktop's sidebar, and what it opened on the right.
///
/// Both layouts read the same navigation state, `AppModel.paths`, so a window
/// resized across the line keeps the open session and what was pushed over it:
/// the phone's stack is `[tab root] + path`, the split's detail column is the
/// path's first route with the rest pushed over it.
enum SplitLayout {
    /// Narrower than this the phone's layout stays, even at a regular size
    /// class (an iPad's half of a Split View in landscape is 600–700 points).
    static let minWidth: CGFloat = 700

    static func isSplit(regularWidth: Bool, width: CGFloat) -> Bool {
        regularWidth && width >= minWidth
    }

    /// About a third of the window, and never narrower than a phone's list.
    static func sidebarWidth(window: CGFloat) -> CGFloat {
        min(400, max(320, (window * 0.33).rounded()))
    }

    /// What the detail column shows at its root: the path's first route.
    static func head(_ path: [AppModel.Route]) -> AppModel.Route? { path.first }

    /// What's pushed over the detail column's root.
    static func tail(_ path: [AppModel.Route]) -> [AppModel.Route] { Array(path.dropFirst()) }

    /// The path after the detail column's stack changed (Back, a swipe).
    static func path(head: AppModel.Route?, tail: [AppModel.Route]) -> [AppModel.Route] {
        guard let head else { return [] }
        return [head] + tail
    }

    /// Opening a route. On the phone it goes on top of the stack. In the
    /// split, what the list opens (a session, a computer, a settings page)
    /// replaces the detail column, as the desktop's sidebar does; what a
    /// detail screen opens (a pull request) goes on top of it.
    static func push(_ route: AppModel.Route, onto path: [AppModel.Route], split: Bool) -> [AppModel.Route] {
        guard split, route.selectsInSidebar else { return path + [route] }
        return [route]
    }

    /// The session the split's list marks as open.
    static func selectedThread(_ path: [AppModel.Route], split: Bool) -> String? {
        guard split, case let .thread(id, _, _)? = path.first else { return nil }
        return id
    }

    /// Whether a session is still open anywhere: its draft goes when it's
    /// closed, not when a resize redraws it.
    static func isOpen(_ threadID: String, in paths: [AppModel.Tab: [AppModel.Route]]) -> Bool {
        paths.values.contains { path in
            path.contains { route in
                if case let .thread(id, _, _) = route { return id == threadID }
                return false
            }
        }
    }
}

extension AppModel.Route {
    /// A route the tab roots open: in the split it's the detail column's root.
    var selectsInSidebar: Bool {
        switch self {
        case .thread, .computer, .account, .appearance, .notifications, .voice, .cloudUse: true
        case .pullRequest: false
        }
    }
}
