import SwiftUI

/// Links the phone opens that come from a computer or an agent (MB-4, MB-6).
/// An agent's transcript, a pull request or a sign-in page could carry
/// `halterio://pair?…` (straight back into pairing), `tel:`, `sms:` or
/// another app's scheme behind harmless-looking text.
enum SafeLinks {
    /// An http(s) link with a host: all a transcript link may open, as on Android and the web.
    static func isWebLink(_ url: URL) -> Bool {
        guard let scheme = url.scheme?.lowercased(), scheme == "https" || scheme == "http" else { return false }
        return !(url.host() ?? "").isEmpty
    }

    /// `string` as an https URL with a host and no user info, or nil.
    static func https(_ string: String) -> URL? {
        guard let url = URL(string: string.trimmingCharacters(in: .whitespacesAndNewlines)),
              url.scheme?.lowercased() == "https", !(url.host() ?? "").isEmpty, url.user() == nil else { return nil }
        return url
    }

    /// A pull request's page: https on github.com only, as the hand-off already does.
    static func pullRequest(_ string: String) -> URL? {
        guard let url = https(string), url.host()?.lowercased() == "github.com" else { return nil }
        return url
    }

    /// What a tapped link in markdown does: the browser for http(s), nothing for anything else.
    static func decide(_ url: URL) -> OpenURLAction.Result { isWebLink(url) ? .systemAction : .discarded }

    @MainActor static var webLinksOnly: OpenURLAction { OpenURLAction { decide($0) } }
}
