import XCTest
@testable import Halterio

final class AccountLockTests: XCTestCase {
    private let pixel = JoinRequest(id: "phone-1", name: "Pixel 9", kind: "phone", platform: "android", code: "4821-0937-5512-6630")

    func testTheCardFollowsTheState() {
        XCTAssertEqual(AccountLockState().card, .hidden)
        XCTAssertEqual(AccountLockState(available: true).card, .off)
        // Off asks for nothing: signing in is enough.
        XCTAssertEqual(AccountLockState(available: true, devices: 3).attentionCount, 0)
        XCTAssertEqual(AccountLockState(available: true, enabled: true, joinCode: "1111-2222-3333-4444").card, .waiting(code: "1111-2222-3333-4444"))
        XCTAssertEqual(AccountLockState(available: true, enabled: true, approved: true, pending: [pixel]).card, .on(requests: [pixel]))
        // F3-4: a lock this phone holds back asks the person first.
        let held = LockConfirmCard(sig: "s", title: "Account lock was turned on from “Mac mini”", body: "")
        XCTAssertEqual(AccountLockState(available: true, confirm: held).card, .confirm(held))
        XCTAssertEqual(AccountLockState(available: true, confirm: held).attentionCount, 1)
    }

    func testCopyIsSentenceCaseWithCurlyApostrophes() {
        XCTAssertEqual(pixel.title, "Pixel 9 wants to join your account")
        XCTAssertEqual(JoinRequest(id: "x", name: " ", kind: "cloud", platform: "", code: "").title, "A device wants to join your account")
        XCTAssertEqual(JoinRequest(id: "x", name: "", kind: "cloud", platform: "", code: "").kindLabel, "Cloud computer")
        XCTAssertFalse(accountLockOffCopy.contains("'"))
    }

    func testEachRequestIsAnnouncedOnceAndOnlyOnAnApprovedPhone() {
        var alerts = JoinAlerts()
        var state = AccountLockState(available: true, enabled: true, approved: true, pending: [pixel])
        XCTAssertEqual(alerts.take(state), [pixel])
        XCTAssertEqual(alerts.take(state), [])
        let browser = JoinRequest(id: "browser-1", name: "Chrome on macOS", kind: "browser", platform: "web", code: "0384-2291-7765-1408")
        state.pending.append(browser)
        XCTAssertEqual(alerts.take(state), [browser])
        var waiting = AccountLockState(available: true, enabled: true, approved: false, pending: [JoinRequest(id: "z", name: "Z", kind: "phone", platform: "", code: "1")])
        XCTAssertEqual(alerts.take(waiting), [])
        waiting.approved = true
        XCTAssertEqual(alerts.take(waiting).map(\.id), ["z"])
    }

    func testTheCodeShowsInItsGroups() {
        XCTAssertEqual(joinCodeGroups("4821-0937-5512-6630"), ["4821", "0937", "5512", "6630"])
        XCTAssertEqual(joinCodeGroups("ABCDEF"), ["ABCDEF"])
        XCTAssertEqual(pixel.detail, "Phone · Android")
        XCTAssertEqual(JoinRequest(id: "x", name: "mac", kind: "computer", platform: "macos", code: "").detail, "Computer · macOS")
        XCTAssertEqual(JoinRequest(id: "x", name: "box", kind: "cloud", platform: "", code: "").detail, "Cloud computer")
    }

    func testAWaitingPhoneSaysWhereToGo() {
        let mac = AccountMember(id: "a", name: "MacBook Pro", kind: "computer", platform: "macos", status: .approved)
        let chrome = AccountMember(id: "b", name: "Chrome on macOS", kind: "browser", platform: "web", status: .approved)
        let pixel = AccountMember(id: "c", name: "Pixel 9", kind: "phone", platform: "android", status: .approved)
        let unnamed = AccountMember(id: "d", name: "", kind: "phone", platform: "ios", status: .approved)
        XCTAssertNil(approverNames([]))
        XCTAssertEqual(approverNames([mac]), "MacBook Pro")
        XCTAssertEqual(approverNames([mac, mac]), "MacBook Pro")
        XCTAssertEqual(approverNames([mac, chrome]), "MacBook Pro or Chrome on macOS")
        XCTAssertEqual(approverNames([mac, chrome, pixel]), "MacBook Pro, Chrome on macOS or Pixel 9")
        XCTAssertEqual(approverNames([mac, chrome, pixel, unnamed]), "MacBook Pro, Chrome on macOS, Pixel 9 or another of your devices")
        XCTAssertEqual(unnamed.displayName, "A phone")
    }

    func testAComputerThatCantShowTheRequestIsntWhereToGo() {
        let laptop = AccountMember(id: "a", name: "Laptop", kind: "computer", platform: "windows", status: .approved, offline: true)
        let pixel = AccountMember(id: "c", name: "Pixel 9", kind: "phone", platform: "android", status: .approved)
        let both = waitingCopy([laptop, pixel])
        XCTAssertTrue(both.hasPrefix("Open Halterio on Pixel 9 and approve"), both)
        XCTAssertTrue(both.contains("If nothing is waiting there, restart Halterio on it."), both)
        XCTAssertFalse(both.contains("Laptop"), both)
        let alone = waitingCopy([laptop])
        XCTAssertTrue(alone.hasPrefix("Laptop can approve this phone, but Halterio isn’t connected there now."), alone)
        XCTAssertTrue(alone.contains("restart it"), alone)
        XCTAssertTrue(waitingCopy([]).contains("recovery code"))
        XCTAssertFalse((both + alone).contains("'"))
    }

    func testTheSettingsBadgeCountsWhatNeedsYou() {
        XCTAssertEqual(AccountLockState(available: true).attentionCount, 0)
        XCTAssertEqual(AccountLockState(available: true, enabled: true, joinCode: "1").attentionCount, 1)
        XCTAssertEqual(AccountLockState(available: true, enabled: true, approved: true).attentionCount, 0)
        XCTAssertEqual(AccountLockState(available: true, enabled: true, approved: true, pending: [pixel, pixel]).attentionCount, 2)
        let members = [AccountMember(id: "a", name: "a", kind: "phone", platform: "")]
        XCTAssertEqual(AccountLockState(available: true, devices: 4).deviceCount, 4)
        XCTAssertEqual(AccountLockState(available: true, devices: 4, members: members).deviceCount, 1)
    }
}
