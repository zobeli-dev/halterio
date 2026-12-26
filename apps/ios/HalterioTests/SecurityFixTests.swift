import Foundation
import SwiftUI
import Testing
@testable import Halterio

/// The phone's side of the 2026-12-05 security audit (docs/security/full-audit-2026-12-05.md).
struct SecurityFixTests {
    // M-02: a link never pairs by itself.

    @Test func aPairingLinkLeadsToAConfirmationNeverStraightToPairing() throws {
        let start = PairingOffer.start(PairingOfferTests.uri, now: Date(timeIntervalSince1970: 1_700_000_000))
        guard case let .confirm(offer, uri) = start else {
            Issue.record("expected a confirmation, got \(start)")
            return
        }
        #expect(offer.name == "Daniel's MacBook Pro & co")
        #expect(uri == PairingOfferTests.uri)
        if case .confirm = PairingOffer.start(PairingOfferTests.uri, now: Date(timeIntervalSince1970: 1_900_000_000)) {
            Issue.record("an expired link was offered")
        }
        if case .confirm = PairingOffer.start("https://example.com") { Issue.record("a web link was offered") }
    }

    // MB-1: a pairing never takes over a known computer's id.

    @Test func aPairingNeverTakesOverAKnownIDWithAnotherKey() {
        let paired = [KnownHostKey(hostId: "mac", hostKey: Data(repeating: 1, count: 32))]
        #expect(pairingConflict(hostId: "mac", hostKey: Data(repeating: 1, count: 32), paired: paired, listedKey: nil) == nil)
        #expect(pairingConflict(hostId: "studio", hostKey: Data(repeating: 2, count: 32), paired: paired, listedKey: nil) == nil)
        #expect(pairingConflict(hostId: "mac", hostKey: Data(repeating: 2, count: 32), paired: paired, listedKey: nil) != nil)
        #expect(pairingConflict(hostId: "laptop", hostKey: Data(repeating: 2, count: 32), paired: paired, listedKey: Data(repeating: 3, count: 32)) != nil)
        // F1-14: at dial time a pairing the account lists with another key isn't dialed.
        #expect(pairedKeyShadowed(pairedKey: Data(repeating: 1, count: 32), listedKey: Data(repeating: 2, count: 32)))
        #expect(!pairedKeyShadowed(pairedKey: Data(repeating: 1, count: 32), listedKey: Data(repeating: 1, count: 32)))
        #expect(!pairedKeyShadowed(pairedKey: Data(repeating: 1, count: 32), listedKey: nil))
        #expect(pairingDirectoryUnreadable().contains("didn’t pair"))
    }

    // MB-2: a notification answers only its own request.

    @Test @MainActor func aNotificationAnswersOnlyItsOwnRequest() async throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        let waiting = try #require(workspace.threads.first { $0.pending != nil })
        let id = try #require(waiting.pending?.id)
        #expect(NotificationRules.answer(requestID: id, thread: waiting, online: true) == .answer)
        // Another request waits now: never answered from the old notification.
        #expect(NotificationRules.answer(requestID: "older", thread: waiting, online: true) == .replaced)
        #expect(NotificationRules.answer(requestID: "", thread: waiting, online: true) == .replaced)
        // Not known yet: wait for the link.
        #expect(NotificationRules.answer(requestID: "older", thread: waiting, online: false) == .wait)
        #expect(NotificationRules.answer(requestID: "older", thread: nil, online: true) == .wait)
        var answered = waiting
        answered.pending = nil
        answered.indicator = .working
        #expect(NotificationRules.answer(requestID: id, thread: answered, online: true) == .answered)
        // The workspace refuses an answer for another request id.
        #expect(await !workspace.respondNow(to: waiting.id, .allow, requestID: "older"))
        #expect(workspace.thread(waiting.id)?.pending != nil)
        #expect(await workspace.respondNow(to: waiting.id, .allow, requestID: id))
    }

    // MB-4, MB-6: links from an agent or a computer.

    @Test func transcriptLinksOpenOnlyOverHTTP() {
        #expect(SafeLinks.isWebLink(URL(string: "https://example.com/a")!))
        #expect(SafeLinks.isWebLink(URL(string: "http://example.com")!))
        #expect(!SafeLinks.isWebLink(URL(string: "halterio://pair?v=1")!))
        #expect(!SafeLinks.isWebLink(URL(string: "tel:+15551234")!))
        #expect(!SafeLinks.isWebLink(URL(string: "sms:+15551234")!))
    }

    @Test func pullRequestAndSignInLinksOpenOnlyOverHTTPS() {
        #expect(SafeLinks.https("https://example.com/login") != nil)
        #expect(SafeLinks.https("http://example.com") == nil)
        #expect(SafeLinks.https("halterio://pair?v=1") == nil)
        #expect(SafeLinks.https("https://user@example.com") == nil)
        #expect(SafeLinks.pullRequest("https://github.com/acme/app/pull/1") != nil)
        #expect(SafeLinks.pullRequest("https://evil.example/acme/app/pull/1") == nil)
        #expect(SafeLinks.pullRequest("halterio://pair?v=1") == nil)
    }

    // WB-1: Direct Link pins survive a restart.

    @Test @MainActor func directLinkPinsAreKept() throws {
        let directory = FileManager.default.temporaryDirectory.appending(path: "pins-\(UUID().uuidString)")
        defer { try? FileManager.default.removeItem(at: directory) }
        let store = PairedHostStore(directory: directory)
        #expect(store.dlPins.isEmpty)
        store.addDLPins(["mac", "studio"])
        store.addDLPins(["mac"])
        #expect(PairedHostStore(directory: directory).dlPins == ["mac", "studio"])
        #expect(PairedHostStore(directory: nil).dlPins.isEmpty)
    }
}
