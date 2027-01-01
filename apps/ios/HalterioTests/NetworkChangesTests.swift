import Testing
@testable import Halterio

struct NetworkChangesTests {
    /// Which of `networks`, reported one after another, count as a change.
    private func changes(_ networks: [String?]) -> [Bool] {
        var changes = NetworkChanges()
        return networks.map { changes.isChange(to: $0) }
    }

    @Test func onlyAnotherNetworkOrOneThatCameBackIsAChange() {
        let wifi = "en0 192.168.1.1"
        let seen = changes([wifi, wifi, "pdp_ip0", nil, nil, "pdp_ip0", "pdp_ip0"])
        #expect(seen == [false, false, true, false, false, true, false])
    }

    @Test func aNetworkAfterStartingWithoutOneIsAChange() {
        #expect(changes([nil, "en0"]) == [false, true])
    }
}
