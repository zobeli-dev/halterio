import Foundation
import Testing
@testable import Halterio

/// WSL distros through a paired Windows computer (W7c). The rules (which
/// relayed devices are distros, the projects' order, the "on <computer>"
/// name) are `crates/mobile-link`'s `relayed.rs`, tested in Rust; these check
/// the bindings and that the screens' model uses them.
@MainActor
struct WslDistroTests {
    @Test func theBindingsListTheHostsProjectsThenTheDistros() {
        let devices = [
            RelayedDevice(id: "ubuntu", name: "Ubuntu (WSL)", capabilities: ["relayed-device"]),
            RelayedDevice(id: "cloud", name: "Cloud computer", capabilities: ["relayed-device", "cloud-computer"]),
        ]
        let distros = relayedDistros(hostId: "pc", devices: devices)
        #expect(distros.map(\.id) == ["ubuntu"])
        let sections = projectSections(hostId: "pc", distros: distros, projects: [
            ProjectRow(id: "u1", deviceId: "ubuntu", name: "engine", deleted: false),
            ProjectRow(id: "p1", deviceId: "pc", name: "site", deleted: false),
            ProjectRow(id: "c1", deviceId: "cloud", name: "billing", deleted: false),
        ])
        #expect(sections.map(\.projectIds) == [["p1"], ["u1"]])
        #expect(sections.map(\.title) == [nil, "Ubuntu (WSL)"])
        #expect(relayedDeviceName(deviceName: "Ubuntu (WSL)", hostName: "Gaming PC") == "Ubuntu (WSL) on Gaming PC")
    }

    @Test func theWindowsComputerCarriesItsDistroAndItsProjects() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, wslDistro: true)
        let pc = try #require(workspace.host("gaming-pc"))
        #expect(pc.distros.map(\.name) == ["Ubuntu (WSL)"])
        #expect(pc.projects.map(\.id) == ["pc-site", "wsl-engine", "wsl-dotfiles"])
        #expect(pc.projects.filter { $0.computerID != nil }.allSatisfy { $0.computerName == "Ubuntu (WSL)" })
        // Without the flag the demo is as before.
        #expect(DemoBackend.makeWorkspace(speed: 0).host("gaming-pc") == nil)
    }

    @Test func aSessionInADistrosProjectRunsThereAndSaysSo() throws {
        let workspace = DemoBackend.makeWorkspace(speed: 0, wslDistro: true)
        let engine = try #require(workspace.host("gaming-pc")?.projects.first { $0.id == "wsl-engine" })
        let id = workspace.createThread(
            hostID: "gaming-pc", project: engine, branch: "main", newWorktree: true,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            prompt: "Port the build script"
        )
        let thread = try #require(workspace.thread(id))
        #expect(thread.computerID == "wsl-ubuntu")
        #expect(workspace.placeName(of: thread) == "Ubuntu (WSL) on Gaming PC")
        // A distro is not a Cloud computer: no cloud mark.
        #expect(workspace.cloudPlaceName(of: thread) == nil)
        // The computer's own projects stay on the computer.
        let site = try #require(workspace.host("gaming-pc")?.projects.first { $0.id == "pc-site" })
        let own = workspace.createThread(
            hostID: "gaming-pc", project: site, branch: "main", newWorktree: false,
            model: ModelChoice(harness: .claudeCode, model: "Opus 5.5", reasoning: "high"), access: .acceptEdits,
            prompt: "Fix the footer"
        )
        #expect(workspace.thread(own)?.computerID == nil)
    }
}
