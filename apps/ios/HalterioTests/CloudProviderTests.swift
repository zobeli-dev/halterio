import Foundation
import Testing
@testable import Halterio

/// The person's cloud provider accounts (docs/design/cloud-providers.md §1)
/// as the phone's screens drive them, against the demo's scripted ones.
@MainActor
struct CloudProviderTests {
    private func workspace(_ state: DemoProviders.State) -> Workspace {
        DemoBackend.makeWorkspace(speed: 0, signedIn: true, providers: state)
    }

    @Test func aConnectedAccountSaysWhatIsInIt() throws {
        let providers = try #require(workspace(.connected).cloudProviders)
        let boat = try #require(providers.connections.first)
        #expect(boat.name == "Boat" && boat.state == "Connected" && boat.note == nil)
        #expect(boat.detail == "dani@halterio-demo.dev · 2 Cloud computers")
        #expect(providers.makesComputers && providers.places.isEmpty)
        #expect(providers.others.map(\.id) == ["sprites", "freestyle", "railway", "daytona"])
        #expect(workspace(.several).cloudProviders?.places.map(\.title) == ["New Cloud computers", "New sandboxes"])
    }

    @Test func anEdgeFromBeforeCloudProvidersShowsNothingOfThem() {
        let old = workspace(.old)
        #expect(old.cloudProviders == nil)
        #expect(!old.needsCloudProvider)
        #expect(old.accountCloud?.canAdd == true)
        // Signed out there is no Cloud, so nothing to connect either.
        #expect(!DemoBackend.makeWorkspace(speed: 0).needsCloudProvider)
    }

    /// New session on Cloud: what is missing, and only a step that helps.
    @Test func aCloudSessionWithoutAComputerSaysWhatHelps() throws {
        #expect(workspace(.connected).cloudComputerNeed == nil && workspace(.reconnect).cloudComputerNeed == nil)
        #expect(workspace(.old).cloudComputerNeed == nil)
        let none = try #require(workspace(.none).cloudComputerNeed)
        #expect(none.button == "Connect a cloud provider" && none.provider == nil)
        // Daytona alone: a provider is connected, and none that would do.
        let sandboxes = workspace(.sandboxes)
        #expect(!sandboxes.needsCloudProvider && sandboxes.accountCloud?.canAdd == false)
        let need = try #require(sandboxes.cloudComputerNeed)
        #expect(need.text == "What you have connected runs only sandboxes. Connect Boat, Fly.io Sprites or Freestyle to send this.")
        #expect(sandboxes.cloudProviders?.addNote?.contains("Connect Boat, Fly.io Sprites or Freestyle to add") == true)
    }

    /// Where no provider is offered, a computer that has no Cloud either isn't
    /// blamed for it.
    @Test func whereNoProviderIsOfferedNobodyIsSentToSignInOnTheComputer() {
        let workspace = workspace(.unoffered)
        #expect(workspace.cloudProviders == nil && workspace.cloudComputerNeed == nil)
        #expect(workspace.cloud("studio").access == .unavailable(.notSignedIn))
        #expect(workspace.cloudUnavailableLine(workspace.host("studio")) == "Cloud isn’t available for this account yet.")
        #expect(workspace.cloudUnavailableLine(nil) == "Cloud isn’t available for this account yet.")
        // With a provider to connect, the computer really is signed out.
        workspace.accountCloud?.providers = self.workspace(.none).accountCloud?.providers
        #expect(workspace.cloudUnavailableLine(workspace.host("studio"))?.hasPrefix("Sign in to Halterio on Studio") == true)
    }

    /// The edge's list decides over the phone's own pairings with Cloud
    /// computers, and only when it says what is left.
    @Test func aPairingGoesOnlyWhenTheAccountHasNoSuchComputer() throws {
        let store = PairedHostStore(directory: nil)
        let (_, live) = LiveBackend.makeWorkspace(store: store)
        store.upsert(PairedHost(
            id: "cloud-1", name: "Cloud computer", hostKey: Data(repeating: 1, count: 32), fingerprint: "", addresses: [],
            scopes: [], pairedAt: .now, cloudComputerID: "cc-1"
        ))
        let account = Account.dev(edgeUrl: "http://127.0.0.1:9", userId: "u", orgId: "o")
        var cloud = AccountCloud()
        cloud.providers = workspace(.none).accountCloud?.providers
        live.accountCloud = cloud
        // No list on that edge, though nothing is connected.
        live.apply(try Wire.decode(WireCloudComputers.self, #"{"computers":[],"available":false,"nothingLeft":false}"#), account: account)
        #expect(store.hosts.count == 1)
        live.apply(try Wire.decode(WireCloudComputers.self, #"{"computers":[],"available":false,"nothingLeft":true}"#), account: account)
        #expect(store.hosts.isEmpty)
    }

    @Test func aKeyConnectsAProviderAndARefusedOneSaysWhy() async {
        let workspace = workspace(.none)
        #expect(workspace.needsCloudProvider)
        #expect(workspace.accountCloud?.canAdd == false)
        #expect(await workspace.connectCloudProvider("boat", key: "bad") == "Boat doesn’t accept this API key. Check it, or make a new one.")
        #expect(workspace.needsCloudProvider)
        #expect(await workspace.connectCloudProvider("boat", key: "boat_1") == nil)
        #expect(!workspace.needsCloudProvider)
        #expect(workspace.accountCloud?.canAdd == true)
        // One that runs only sandboxes has no room for a Cloud computer.
        let sandboxes = self.workspace(.none)
        #expect(await sandboxes.connectCloudProvider("daytona", key: "k") == nil)
        #expect(sandboxes.cloudProviders?.makesComputers == false)
        #expect(sandboxes.accountCloud?.canAdd == false)
    }

    @Test func aSignInIsAskedAboutUntilItLands() async throws {
        let workspace = workspace(.reconnect)
        #expect(workspace.cloudProviders?.connections.first?.needsReconnect == true)
        #expect(workspace.accountCloud?.canAdd == false)
        let signIn = try await workspace.startCloudProviderSignIn("boat")
        #expect(await workspace.cloudProviderSignInStep(signIn) == .waiting)
        #expect(await workspace.cloudProviderSignInStep(signIn) == .waiting)
        #expect(await workspace.cloudProviderSignInStep(signIn) == .connected)
        #expect(workspace.cloudProviders?.connections.first?.needsReconnect == false)
        #expect(workspace.accountCloud?.canAdd == true)
    }

    @Test func disconnectingAsksAboutTheMachinesLeft() async throws {
        let workspace = workspace(.connected)
        let boat = try #require(workspace.cloudProviders?.connections.first)
        #expect(boat.hasMachines && boat.disconnectText.contains("2 Cloud computers"))
        guard case .machinesLeft = try await workspace.disconnectCloudProvider(boat, forget: false) else {
            Issue.record("disconnected with machines in it")
            return
        }
        #expect(workspace.cloudProviders?.connections.count == 1)
        guard case .done = try await workspace.disconnectCloudProvider(boat, forget: true) else {
            Issue.record("didn’t disconnect")
            return
        }
        #expect(workspace.needsCloudProvider)
        #expect(workspace.accountCloud?.computers.isEmpty == true)
        #expect(workspace.hosts.allSatisfy { !$0.isCloudComputer })
    }

    @Test func newMachinesGoWhereThePersonSays() async {
        let workspace = workspace(.several)
        #expect(workspace.cloudProviders?.places.map(\.connectionId) == ["cx-demo-boat", "cx-demo-boat"])
        #expect(await workspace.setCloudMachinePlace(.sandboxes, connectionID: "cx-demo-daytona") == nil)
        #expect(workspace.cloudProviders?.places.map(\.connectionId) == ["cx-demo-boat", "cx-demo-daytona"])
    }
}
