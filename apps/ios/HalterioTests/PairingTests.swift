import Foundation
import Testing
@testable import Halterio

/// Cases from `crates/remote/src/offer.rs` tests, so the Swift parser accepts
/// and rejects the same links as the host.
struct PairingOfferTests {
    // `Offer::to_uri` for the Rust test offer: key [3; 32], secret [9; 32].
    static let key = Data(repeating: 3, count: 32).base64URL
    static let secret = Data(repeating: 9, count: 32).base64URL
    static let uri = "halterio://pair?v=1&d=dev-1&n=Daniel%27s%20MacBook%20Pro%20%26%20co&k=\(key)&s=\(secret)&a=192.168.1.20:28655,%5Bfd7a%3A115c%3Aa1e0%3A%3A1%5D:28655,mac.tail1234.ts.net:28655&e=1800000000"

    @Test func parsesTheHostsLink() throws {
        let offer = try PairingOffer.parse(Self.uri)
        #expect(offer.deviceID == "dev-1")
        #expect(offer.name == "Daniel's MacBook Pro & co")
        #expect(offer.hostKey == Data(repeating: 3, count: 32))
        #expect(offer.secret == Data(repeating: 9, count: 32))
        #expect(offer.addresses == ["192.168.1.20:28655", "[fd7a:115c:a1e0::1]:28655", "mac.tail1234.ts.net:28655"])
        #expect(offer.expiresAt == Date(timeIntervalSince1970: 1_800_000_000))
        #expect(offer.isExpired(now: Date(timeIntervalSince1970: 1_800_000_000)))
    }

    @Test func ignoresUnknownParameters() throws {
        _ = try PairingOffer.parse(Self.uri + "&future=1")
    }

    @Test(arguments: [
        uri.replacingOccurrences(of: "v=1", with: "v=2"),
        uri.replacingOccurrences(of: "&e=", with: "&e=x"),
        uri + "&d=again",
        uri.replacingOccurrences(of: "&k=", with: "&k=AAAA"),
        uri.replacingOccurrences(of: "&s=", with: "&x="),
        uri.replacingOccurrences(of: "halterio://", with: "https://"),
        uri.replacingOccurrences(of: "192.168.1.20:28655", with: "192.168.1.20"),
        uri.replacingOccurrences(of: "192.168.1.20:28655", with: "a b:1"),
        uri.replacingOccurrences(of: "n=Daniel%27s%20MacBook%20Pro%20%26%20co", with: "n=%0A%20%09"),
        uri.replacingOccurrences(of: "n=Daniel", with: "n=%FF"),
        uri.replacingOccurrences(of: "n=Daniel", with: "n=%4"),
        uri.replacingOccurrences(of: "n=Daniel", with: "n=%+1Daniel"),
        uri + "&" + String(repeating: "x", count: PairingOffer.maxLength),
    ])
    func rejectsWhatTheHostRejects(_ bad: String) {
        #expect(throws: PairingOffer.ParseError.self) { try PairingOffer.parse(bad) }
    }
}

struct PairingCodeTests {
    @Test func roundTripsAndForgivesTyping() throws {
        let code = try #require(PairingCode.parse("7K3M-Q9XZ-2B4H"))
        #expect(code.description == "7K3M-Q9XZ-2B4H")
        #expect(PairingCode.parse("7k3m q9xz 2b4h") == code)
        // Crockford look-alikes.
        #expect(PairingCode.parse("O000-0000-000I") == PairingCode.parse("0000-0000-0001"))
        #expect(PairingCode.parse("7K3M-Q9XZ-2B4") == nil)
        #expect(PairingCode.parse("7K3M-Q9XZ-2B4U") == nil)
    }

    @Test func formatsAsTheUserTypes() {
        #expect(PairingCode.format("7k3mq9") == "7K3M-Q9")
        #expect(PairingCode.format("7K3M-Q9XZ-2B4H-EXTRA") == "7K3M-Q9XZ-2B4H")
    }
}

private extension Data {
    var base64URL: String {
        base64EncodedString().replacingOccurrences(of: "+", with: "-").replacingOccurrences(of: "/", with: "_").replacingOccurrences(of: "=", with: "")
    }
}
