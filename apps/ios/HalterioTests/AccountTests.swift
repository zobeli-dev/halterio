import Foundation
import Testing
@testable import Halterio

/// The Halterio account on the phone (docs/design/mobile-app.md §4.10): what
/// the screens read once signed in, and the wire shapes behind it.
@MainActor
struct AccountTests {
    @Test func signedOutNothingChanges() {
        let workspace = DemoBackend.makeWorkspace(speed: 0)
        #expect(workspace.accountCloud == nil)
        #expect(workspace.listedHosts.map(\.id) == ["studio", "air", "build-box"])
        #expect(workspace.hosts.allSatisfy { $0.paired && !$0.onAccount && !$0.isCloudComputer })
    }

    @Test func signedInTheAccountsComputersJoinThePairedOnes() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        // Studio is both; the Mac mini is only the account's.
        let studio = try #require(workspace.host("studio"))
        #expect(studio.paired && studio.onAccount)
        let mini = try #require(workspace.host("mini"))
        #expect(!mini.paired && mini.onAccount)
        #expect(mini.link == .connected(.relay, rttMilliseconds: 92))
        #expect(mini.accessSource == .accountDefault)
        #expect(mini.scopes == [.observe, .drive, .review, .cloud])
        // The Cloud computer the phone reaches itself has its card in the
        // Cloud section, not among the computers.
        #expect(workspace.listedHosts.map(\.id) == ["studio", "air", "build-box", "mini"])
        let cloud = try #require(workspace.host("cloud-1"))
        #expect(cloud.isCloudComputer && cloud.kind == .cloud)
        #expect(cloud.accessSource == .reported)
        #expect(cloud.scopes == [.observe, .drive, .review, .workspace])
        #expect(workspace.accountComputer(cloud)?.name == "Cloud computer")
        #expect(workspace.cloudHost(try #require(cloud.cloudComputerID))?.id == "cloud-1")
    }

    @Test func aReportedGrantEvenAnEmptyOneReplacesSavedAccess() throws {
        func read(_ json: String) throws -> PhoneAccess {
            let reply = try Wire.decode(WirePhoneAccess.self, json)
            return PhoneAccess(granted: reply.grantedScopes, pairing: ["observe", "workspace"],
                               signedIn: true, cloudComputer: false, cloud: .available)
        }
        let older = try read(#"{"version":"older"}"#)
        #expect(older.source == .pairing)
        #expect(older.scopes == [.observe, .workspace, .cloud])
        let denied = try read(#"{"grantedScopes":[]}"#)
        #expect(denied.source == .reported)
        #expect(denied.scopes.isEmpty)
        let current = try read(#"{"grantedScopes":["admin","review","future","review"]}"#)
        #expect(current.source == .reported)
        #expect(current.scopes == [.review, .admin])
    }

    @Test func cloudAccessRequiresSignInAndAComputerThatCanOfferIt() {
        for granted: [String]? in [nil, ["observe", "cloud"]] {
            let signedOut = PhoneAccess(granted: granted, pairing: ["cloud"], signedIn: false,
                                        cloudComputer: false, cloud: .available)
            #expect(!signedOut.scopes.contains(.cloud))
            let cloud = PhoneAccess(granted: granted, pairing: ["cloud"], signedIn: true,
                                    cloudComputer: true, cloud: .available)
            #expect(!cloud.scopes.contains(.cloud))
        }
        let missing = PhoneAccess(granted: nil, pairing: nil, signedIn: false, cloudComputer: false, cloud: .unknown)
        #expect(missing.scopes.isEmpty)
        let account = PhoneAccess(granted: nil, pairing: nil, signedIn: true, cloudComputer: false, cloud: .unknown)
        #expect(account.source == .accountDefault)
        #expect(account.scopes == [.observe, .drive, .review, .cloud])
        let refused = PhoneAccess(granted: nil, pairing: nil, signedIn: true, cloudComputer: false, cloud: .unavailable(.missingScope))
        #expect(refused.scopes == [.observe, .drive, .review])
    }

    @Test func currentProjectPermissionOutranksAnEarlierFolderProbe() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        var host = try #require(workspace.host("cloud-1"))
        workspace.projectAccess[host.id] = false
        #expect(workspace.addProjectBlocker(host) == nil)
        host.scopes = []
        workspace.projectAccess[host.id] = true
        #expect(workspace.addProjectBlocker(host) != nil)
    }

    @Test func olderHostsCanStillConfirmIndividualPermissions() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        let air = try #require(workspace.host("air"))
        #expect(workspace.phoneAccess(to: .workspace, on: air).source == .pairing)
        workspace.projectAccess[air.id] = true
        let folders = workspace.phoneAccess(to: .workspace, on: air)
        #expect(folders.allowed && folders.source == .reported)
        let cloud = workspace.phoneAccess(to: .cloud, on: air)
        #expect(!cloud.allowed && cloud.source == .reported)
        #expect(workspace.phoneAccess(to: .admin, on: air).source == .pairing)
        let offline = try #require(workspace.host("build-box"))
        workspace.projectAccess[offline.id] = true
        #expect(workspace.phoneAccess(to: .workspace, on: offline).source == .pairing)
    }

    @Test func aCloudComputersSessionsAreItsOwn() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        let billing = try #require(workspace.thread("cloud-billing"))
        #expect(billing.hostID == "cloud-1")
        #expect(billing.computerID == nil)
        #expect(workspace.placeName(of: billing) == "Cloud computer")
        // The stopped one is still reached through Studio, which relays it.
        let flaky = try #require(workspace.thread("cloud-flaky"))
        #expect(flaky.hostID == "studio")
        #expect(flaky.computerID == "cloud-2")
    }

    @Test func aCloudComputerIsAddedWhileThereIsRoomAndSomewhereToMakeIt() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, signedIn: true)
        var cloud = try #require(workspace.accountCloud)
        #expect(cloud.available && cloud.loaded && cloud.canAdd)
        // An edge from before "How agents use Cloud" has a limit.
        cloud.agentUse = nil
        cloud.limit = cloud.computers.count
        #expect(!cloud.canAdd)
        cloud.limit = 4
        // A provider that no longer accepts the sign-in makes none.
        cloud.providers?.makesComputers = false
        #expect(!cloud.canAdd)
        // An older Cloud computer is left where no provider is offered.
        cloud.providers = readAccountProviders(json: #"{"providers":[],"connections":[]}"#)
        #expect(cloud.available && !cloud.canAdd)
        // An edge from before cloud providers is not asked for one.
        cloud.providers = readAccountProviders(json: "{}")
        #expect(cloud.canAdd)
        cloud.providers = nil
        #expect(cloud.canAdd)
        cloud.available = false
        #expect(!cloud.canAdd)
        #expect(CloudMachine(id: "large", vcpu: 8, memoryGb: 16).title == "Large")
    }

    // MARK: Wire shapes

    @Test func halteriosOwnCloudListCarriesItsRoomAndSizes() throws {
        let json = """
        {"computers":[{"id":"cc-1","name":"Cloud computer","state":"ready","machine":"default","createdAt":1,
          "address":"wss://m-1-28655.on.boat.dev","deviceId":"dev-1","version":"0.6.0"},
          {"id":"cc-2","name":"Cloud computer 2","state":"provisioning","machine":"large","createdAt":2}],
         "limit":2,"machines":[{"id":"default","vcpu":4,"memoryGb":8},{"id":"large","vcpu":8,"memoryGb":16}],
         "latestVersion":"0.6.0","available":true}
        """
        let list = try Wire.decode(WireCloudComputers.self, json)
        #expect(list.available)
        #expect(list.limit == 2)
        #expect(list.machines.map(\.id) == ["default", "large"])
        #expect(list.computers[1].deviceId == nil)
        // A computer's `CloudComputers` reply has none of it (MC1).
        let through = try Wire.decode(WireCloudComputers.self, #"{"computers":[],"available":true}"#)
        #expect(through.limit == 0 && through.machines.isEmpty)
    }

    @Test func aSignInOpensThePageThatWorksFromAPhone() throws {
        // `claude auth login` expects a loopback callback on the computer;
        // its paste page is the one a phone's browser can finish.
        let claude = try Wire.decode(WireAgentLogin.self, """
        {"loginId":"l1","url":"https://claude.ai/oauth/authorize?redirect_uri=http%3A%2F%2Flocalhost%3A54545",
         "mode":"browser","callbackPort":54545,"pasteUrl":"https://claude.ai/oauth/authorize?code=true"}
        """)
        #expect(claude.page == "https://claude.ai/oauth/authorize?code=true")
        // A computer that already answers with the paste page.
        let pasted = try Wire.decode(WireAgentLogin.self, #"{"loginId":"l2","url":"https://claude.ai/paste","mode":"paste-code"}"#)
        #expect(pasted.page == "https://claude.ai/paste")
        // A device code: the page is the one to type it into.
        let codex = try Wire.decode(WireAgentLogin.self, #"{"loginId":"l3","url":"https://auth.openai.com/codex/device","mode":"browser","userCode":"ABCD-1234"}"#)
        #expect(codex.page == "https://auth.openai.com/codex/device")
        #expect(codex.userCode == "ABCD-1234")
    }

    @Test func agentAccountsSayWhoIsSignedIn() throws {
        let rows = try Wire.decode(WireAgentAccounts.self, """
        {"accounts":[{"id":"a1","harness":"claude-code","email":"dani@example.com","planLabel":"Max","active":true,"switchable":true},
                     {"id":"a2","harness":"codex","displayName":"Dani","active":false}],"warnings":[]}
        """).accounts.map(\.model)
        #expect(rows.map(\.harness) == [.claudeCode, .codex])
        #expect(rows[0].label == "dani@example.com · Max")
        #expect(rows[1].label == "Dani")
        #expect(rows[0].active && !rows[1].active)
    }

    // MARK: What the phone keeps

    @Test func aPairingFromBeforeCloudStillLoads() throws {
        let old = #"[{"id":"h1","name":"Studio","hostKey":"AAAA","fingerprint":"43e3","addresses":["10.0.0.2:28655"],"scopes":["observe"],"pairedAt":0}]"#
        let hosts = try JSONDecoder().decode([PairedHost].self, from: Data(old.utf8))
        #expect(hosts[0].cloudComputerID == nil)
        var cloud = hosts[0]
        cloud.cloudComputerID = "cc-1"
        let again = try JSONDecoder().decode(PairedHost.self, from: JSONEncoder().encode(cloud))
        #expect(again.cloudComputerID == "cc-1")
    }

    @Test func theStoredAccountKeepsItsRotatedTokens() throws {
        // A service of its own: never the app's real sign-in.
        let store = AccountStore(service: "dev.halterio.account.tests.\(UUID().uuidString)")
        defer { store.clear() }
        #expect(store.load() == nil)
        // A rotation with nothing stored has no account to go with.
        store.update(accessToken: "a0", refreshToken: "r0")
        #expect(store.load() == nil)
        let stored = StoredAccount(info: DemoData.account, accessToken: "a1", refreshToken: "r1")
        store.save(stored)
        #expect(store.load() == stored)
        store.update(accessToken: "a2", refreshToken: "r2")
        #expect(store.load()?.refreshToken == "r2")
        #expect(store.load()?.info == DemoData.account)
        store.clear()
        #expect(store.load() == nil)
    }

    @Test func aPublicAddressIsNotTheLocalNetwork() {
        #expect(LiveMapping.linkPath("wss://m-6f1d2a90-28655.on.boat.dev") == .internet)
        #expect(LiveMapping.linkPath("192.168.1.24:28655") == .lan)
        #expect(LinkPath.relay.rawValue == "Halterio account")
    }

    @Test func theDemoAccountIsScripted() {
        let signedOut = AccountModel(demo: nil)
        #expect(!signedOut.isSignedIn && !signedOut.canSignIn)
        let signedIn = AccountModel(demo: DemoData.account)
        #expect(signedIn.isSignedIn)
        #expect(signedIn.info?.label == "Dani Demo")
    }

    private func waitUntil(_ what: String, timeout: Duration = .seconds(10), _ condition: @MainActor () -> Bool) async throws {
        let deadline = ContinuousClock.now + timeout
        while !condition() {
            if ContinuousClock.now > deadline {
                Issue.record("timed out waiting for \(what)")
                throw CancellationError()
            }
            try await Task.sleep(for: .milliseconds(20))
        }
    }
}
