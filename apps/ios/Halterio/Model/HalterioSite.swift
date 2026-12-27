import Foundation

/// Pages of the website the app opens in the browser.
enum HalterioSite {
    /// Deleting the account is done there, the same for every app
    /// (docs/design/account-deletion.md).
    static let deleteAccount = URL(string: "https://halterio.com/delete-account")!
    static let privacy = URL(string: "https://halterio.com/privacy")!
}
