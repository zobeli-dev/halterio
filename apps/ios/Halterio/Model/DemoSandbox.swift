import Foundation

// The demo's Cloud sandboxes (the `sandbox…` screens): the running Cloud
// computer's billing session has a sandbox running `cargo test`, the asleep
// one's session has a stopped one, and the edge lists one more whose session
// the phone can't see. `busy` adds ten more sessions on the Cloud computer for
// its busy page (12 agents, 8 sandboxes); `several` gives the billing session
// two more sandboxes its agent added by name. Shared in shape with the Android
// demo.

@MainActor
enum DemoSandbox {
    /// The screens' variations of the billing session's sandbox.
    enum Scenario: String {
        case running, creating, starting, syncing, ready, stopped, error, held, busy, deleted, safety, readOnly, several
    }

    /// Sandboxes that run at once, and that one session may have, at an edge
    /// from before "How agents use Cloud" (`DemoCloudUse`).
    static let limit: UInt32 = 16
    static let sessionLimit: UInt32 = 8

    /// The host's words (crates/engine/src/cloud_sandbox).
    static let folderChanged = "The folder changed while it ran."
    static let readOnlyNote = "This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed."
    static let heldForSafety = "Held for safety: a symbolic link (config/current); a file inside .git (.git/hooks/pre-push). Nothing was applied."
    static let deletedNote = "The sandbox was deleted (on another device, or by Halterio Cloud after a long stop). The next run makes a new one."

    /// The scenario last put in, for the host's runs the demo answers with.
    private(set) static var scenario: Scenario = .running

    /// A record once its sandbox is deleted: the host keeps it a day with why.
    static func deleted(_ record: SandboxRecord) -> SandboxRecord {
        var record = record
        record.state = .deleted
        record.rawState = "deleted"
        record.message = deletedNote
        record.ports = []
        record.heldPatch = nil
        record.liveRuns = 0
        record.updatedAt = millis(.now)
        return record
    }

    static func millis(_ date: Date) -> Int64 { Int64((date.timeIntervalSince1970 * 1000).rounded()) }

    /// Change one of a session's sandboxes in the synced record (nil: its
    /// first), as its host would write it.
    static func change(_ threadID: String, _ name: String?, in workspace: Workspace, _ edit: (inout SandboxRecord) -> Void) {
        guard var record = workspace.sandbox.records[threadID] else { return }
        if record.name == name {
            edit(&record)
            record.updatedAt = millis(.now)
        } else if let index = record.others.firstIndex(where: { $0.name == name }) {
            edit(&record.others[index])
            record.others[index].updatedAt = millis(.now)
        }
        workspace.sandbox.records[threadID] = record
    }

    static func run(
        _ id: String, _ command: String, started: Date, seconds: Double? = nil, exit: Int32? = nil,
        timedOut: Bool = false, stopped: Bool = false, background: Bool = false, changed: UInt32 = 0,
        patch: SandboxPatch? = nil, cores: UInt32 = 8, tail: String = "",
        heldReason: String? = nil, heldForSafety: Bool = false, executables: [String] = [], leftovers: Bool = false
    ) -> SandboxRunInfo {
        let start = millis(started)
        return SandboxRunInfo(
            id: id, command: command, background: background, startedAt: start,
            endedAt: seconds.map { start + Int64($0 * 1000) }, exitCode: exit, timedOut: timedOut, stopped: stopped,
            durationMs: seconds.map { UInt64($0 * 1000) }, changedFiles: changed, patch: patch, cores: cores,
            full: true, cwd: "", outputBytes: UInt64(tail.utf8.count), tail: tail,
            files: (0 ..< changed).map { SandboxFile(path: ["src/billing/webhooks.rs", "Cargo.lock", "migrations/0042_v2_events.sql"][Int($0) % 3], change: $0 == 2 ? "added" : "modified", binary: false) },
            heldReason: heldReason, heldForSafety: heldForSafety, executables: executables, stoppedLeftovers: leftovers
        )
    }

    /// The billing session's runs, newest first: one going, then how the
    /// earlier ones went. The release build made a script executable and left
    /// a process running; in the held scenarios its changes are the held ones,
    /// and in a Read only session none came back.
    static func billingRuns(now: Date, live: Bool, scenario: Scenario = .running) -> [SandboxRunInfo] {
        var runs: [SandboxRunInfo] = []
        if live {
            runs.append(run("r-7c1e", "cargo test --workspace --all-features", started: now.addingTimeInterval(-4 * 60 - 12)))
        }
        runs += [
            run("r-6b0d", "npm run dev -- --port 3000", started: now.addingTimeInterval(-40 * 60), seconds: 31 * 60, stopped: true, background: true, patch: .skipped),
            run(
                "r-5a9c", "cargo build --release -p billing", started: now.addingTimeInterval(-52 * 60), seconds: 2 * 60 + 41, exit: 0,
                changed: [.held, .safety].contains(scenario) ? 3 : 1,
                patch: [.held, .safety].contains(scenario) ? .held : scenario == .readOnly ? .skipped : .applied, cores: 4,
                heldReason: scenario == .held ? folderChanged : scenario == .safety ? heldForSafety : scenario == .readOnly ? readOnlyNote : nil,
                heldForSafety: scenario == .safety, executables: ["scripts/migrate.sh"], leftovers: true
            ),
            run("r-4f8b", "cargo test -p billing webhooks::", started: now.addingTimeInterval(-58 * 60), seconds: 48, exit: 101),
            run("r-3e7a", "cargo test -p billing --test e2e", started: now.addingTimeInterval(-75 * 60), seconds: 600, timedOut: true),
        ]
        return runs
    }

    static func billing(_ scenario: Scenario, hostID: String, now: Date) -> SandboxRecord {
        let live = scenario == .running || scenario == .busy || scenario == .several
        let runs = billingRuns(now: now, live: live, scenario: scenario)
        let state: SandboxState = switch scenario {
        case .running, .busy, .several: .running
        case .creating: .creating
        case .starting: .starting
        case .syncing: .syncing
        case .ready, .held, .safety, .readOnly: .idle
        case .stopped: .stopped
        case .error: .error
        case .deleted: .deleted
        }
        let message: String? = switch scenario {
        case .syncing: "Sending the session’s files and history (38 MB)"
        case .error: cloudAgentMaximumText(maximum: 4)
        case .deleted: deletedNote
        default: nil
        }
        let fresh = scenario == .creating || (scenario == .error)
        return SandboxRecord(
            sessionId: "cloud-billing", sandboxId: fresh && scenario == .error ? nil : "sb-5b0f3c2e",
            hostDeviceId: hostID, state: state, rawState: "\(state)", message: message,
            machine: "large", cores: 8, memoryGb: 16,
            run: fresh ? nil : runs.first, runs: fresh ? [] : runs.map(summary),
            liveRuns: 0,
            ports: [.running, .ready, .held, .safety, .busy, .several].contains(scenario) ? [
                SandboxPortInfo(port: 3000, url: "https://box-node-982dcf1c2436f2b6-3000.on.boat.dev"),
                SandboxPortInfo(port: 8080, url: "https://box-node-982dcf1c2436f2b6-8080.on.boat.dev"),
            ] : [],
            seconds: fresh ? 0 : 5400,
            heldPatch: scenario == .held || scenario == .safety ? SandboxHeld(runId: "r-5a9c", files: [
                SandboxFile(path: "src/billing/webhooks.rs", change: "modified", binary: false),
                SandboxFile(path: "Cargo.lock", change: "modified", binary: false),
                SandboxFile(path: "migrations/0042_v2_events.sql", change: "added", binary: false),
            ], at: millis(now.addingTimeInterval(-50 * 60))) : nil,
            updatedAt: millis(now),
            others: scenario == .several ? named(hostID: hostID, now: now) : []
        )
    }

    /// The `several` scenario's sandboxes the billing session's agent added by
    /// name: a second test shard running, and an arm64 build asleep.
    static func named(hostID: String, now: Date) -> [SandboxRecord] {
        let shard = run("r-8d2f", "cargo test --workspace -- --partition hash:2/2", started: now.addingTimeInterval(-3 * 60 - 40))
        let arm = run(
            "r-81a0", "cargo build --release --target aarch64-unknown-linux-gnu", started: now.addingTimeInterval(-35 * 60),
            seconds: 6 * 60 + 12, exit: 0, cores: 4
        )
        return [
            SandboxRecord(
                sessionId: "cloud-billing", sandboxId: "sb-7e21a9d0", hostDeviceId: hostID, state: .running, rawState: "running",
                message: nil, machine: "large", cores: 8, memoryGb: 16,
                run: summary(shard), runs: [summary(shard)], liveRuns: 0, ports: [], seconds: 1500, heldPatch: nil,
                updatedAt: millis(now), name: "shard-2"
            ),
            SandboxRecord(
                sessionId: "cloud-billing", sandboxId: "sb-3c90f4b2", hostDeviceId: hostID, state: .stopped, rawState: "stopped",
                message: nil, machine: "default", cores: 4, memoryGb: 8,
                run: summary(arm), runs: [summary(arm)], liveRuns: 0, ports: [], seconds: 900, heldPatch: nil,
                updatedAt: millis(now.addingTimeInterval(-20 * 60)), name: "arm64"
            ),
        ]
    }

    /// The record's form of a run: a count of files, no tail.
    static func summary(_ run: SandboxRunInfo) -> SandboxRunInfo {
        var run = run
        run.full = false
        run.tail = ""
        run.files = []
        run.outputBytes = 0
        run.executables = []
        run.stoppedLeftovers = false
        return run
    }

    /// Put the scenario into the signed-in demo.
    static func apply(_ scenario: Scenario, to workspace: Workspace, now: Date) {
        self.scenario = scenario
        guard let billing = workspace.thread("cloud-billing") else { return }
        let host = billing.computerID ?? billing.hostID
        // The sandbox demo also exercises the editable settings switch.
        if let index = workspace.hosts.firstIndex(where: { $0.id == host && $0.isCloudComputer }),
           !workspace.hosts[index].scopes.contains(.admin) {
            workspace.hosts[index].scopes.append(.admin)
        }
        workspace.sandbox.records["cloud-billing"] = Self.billing(scenario, hostID: host, now: now)
        // The asleep computer's session: its sandbox as it last reported,
        // running a long test.
        workspace.sandbox.records["cloud-flaky"] = SandboxRecord(
            sessionId: "cloud-flaky", sandboxId: "sb-91aa07d4", hostDeviceId: "cloud-2", state: .running, rawState: "running",
            message: nil, machine: "default", cores: 4, memoryGb: 8,
            run: summary(run("r-2d1f", "npx playwright test checkout --repeat-each 200", started: now.addingTimeInterval(-5 * 3600), cores: 4)),
            runs: [summary(run("r-2d1f", "npx playwright test checkout --repeat-each 200", started: now.addingTimeInterval(-5 * 3600), cores: 4))],
            liveRuns: 0, ports: [], seconds: 3600 * 2.2, heldPatch: nil, updatedAt: millis(now.addingTimeInterval(-5 * 3600))
        )
        var edge: [EdgeSandbox] = [
            EdgeSandbox(
                id: "sb-91aa07d4", sessionId: "cloud-flaky", sessionTitle: "Find the flaky checkout test", hostDeviceId: "cloud-2",
                hostName: "Cloud computer 2", state: "stopped", machine: "default", vcpu: 4, memoryGb: 8,
                createdAt: millis(now.addingTimeInterval(-6 * 3600)), error: nil, seconds: 3600 * 2.2, run: nil, ports: []
            ),
            EdgeSandbox(
                id: "sb-e04c81b9", sessionId: "s-attic-ci", sessionTitle: "Fix the CI cache", hostDeviceId: "attic", hostName: "Attic",
                state: "ready", machine: "default", vcpu: 4, memoryGb: 8, createdAt: millis(now.addingTimeInterval(-2 * 3600)),
                error: nil, seconds: 3600 * 0.7,
                run: EdgeSandboxRun(id: "r-0a1b", command: "pnpm test --filter api", startedAt: millis(now.addingTimeInterval(-90)), endedAt: nil, exitCode: nil),
                ports: []
            ),
        ]
        // The edge lists no deleted sandbox: only the record says so, for a day.
        if scenario != .deleted {
            edge.insert(
            EdgeSandbox(
                id: "sb-5b0f3c2e", sessionId: "cloud-billing", sessionTitle: billing.title, hostDeviceId: host, hostName: "Cloud computer",
                state: scenario == .stopped ? "stopped" : scenario == .creating ? "provisioning" : "ready", machine: "large",
                vcpu: 8, memoryGb: 16, createdAt: millis(now.addingTimeInterval(-3 * 3600)), error: nil, seconds: 5400,
                run: nil, ports: []
            ), at: 0
            )
        }
        if scenario == .several {
            for (index, one) in named(hostID: host, now: now).enumerated() {
                edge.insert(EdgeSandbox(
                    id: one.sandboxId ?? "", sessionId: "cloud-billing", sessionTitle: billing.title, hostDeviceId: host,
                    hostName: "Cloud computer", state: one.state == .stopped ? "stopped" : "ready", machine: one.machine ?? "default",
                    vcpu: one.cores ?? 4, memoryGb: one.memoryGb ?? 8,
                    createdAt: millis(now.addingTimeInterval(-40 * 60)), error: nil, seconds: one.seconds, run: nil, ports: [],
                    name: one.name
                ), at: index + 1)
            }
        }
        if scenario == .busy { edge += busy(workspace, host: host, now: now) }
        let running = edge.filter { ["ready", "starting", "provisioning"].contains($0.state) }.count
        workspace.sandbox.account = AccountSandboxes(
            sandboxes: edge, limit: limit, running: UInt32(running), available: true,
            sessionLimit: sessionLimit
        )
        (workspace.backend as? DemoBackend)?.cloudUse.publish(workspace)
        addTranscript(workspace, now: now, several: scenario == .several)
    }

    /// Eleven more sessions on the Cloud computer: twelve agents with the
    /// billing session, eight sandboxes between them.
    private static func busy(_ workspace: Workspace, host: String, now: Date) -> [EdgeSandbox] {
        guard let billing = workspace.thread("cloud-billing") else { return [] }
        let work: [(String, String, ChatIndicator, String?, SandboxState)] = [
            ("Speed up the invoice PDF export", "invoices", .working, "cargo bench -p pdf", .running),
            ("Add retries to the Stripe client", "stripe", .working, "cargo test -p stripe-client", .running),
            ("Port the tax tables to 2027", "tax", .awaitingInput, nil, .idle),
            ("Dedupe webhook deliveries", "dedupe", .working, "cargo test -p billing dedupe::", .running),
            ("Profile the ledger query", "ledger", .working, "cargo flamegraph --bin ledger", .syncing),
            ("Write the refunds runbook", "runbook", .working, nil, .stopped),
            ("Bump the Rust toolchain", "toolchain", .awaitingInput, "cargo build --workspace", .creating),
            ("Upgrade sqlx to 0.9", "sqlx", .working, nil, .stopped),
            ("Check the currency rounding", "rounding", .working, nil, .stopped),
            ("Draft the billing changelog", "changelog", .awaitingInput, nil, .stopped),
            ("Tidy the test fixtures", "fixtures", .working, nil, .stopped),
        ]
        var edge: [EdgeSandbox] = []
        for (index, item) in work.enumerated() {
            let id = "busy-\(item.1)"
            workspace.threads.append(ThreadSummary(
                id: id, hostID: billing.hostID, project: billing.project, title: item.0, branch: "halterio/\(item.1)",
                additions: 0, deletions: 0, model: index % 3 == 1 ? DemoComposer.codex : DemoComposer.opus, access: .acceptEdits,
                indicator: item.2, activity: nil, updatedAt: now.addingTimeInterval(Double(-60 * (index + 1))),
                computerID: billing.computerID, computerName: billing.computerName, onCloudComputer: true
            ))
            // Seven of these have a sandbox: with the billing session's, eight.
            guard index < 7 else { continue }
            let live = item.4 == .running
            let started = now.addingTimeInterval(Double(-30 * (index + 2)))
            workspace.sandbox.records[id] = SandboxRecord(
                sessionId: id, sandboxId: "sb-\(item.1)", hostDeviceId: host, state: item.4, rawState: "\(item.4)",
                message: item.4 == .syncing ? "Sending the session’s files" : nil, machine: "default", cores: 4, memoryGb: 8,
                run: item.3.map { summary(run("r-\(item.1)", $0, started: started, seconds: live ? nil : 30, exit: live ? nil : 0, cores: 4)) },
                runs: [], liveRuns: 0, ports: [], seconds: Double(900 * (index + 1)), heldPatch: nil, updatedAt: millis(now)
            )
            edge.append(EdgeSandbox(
                id: "sb-\(item.1)", sessionId: id, sessionTitle: item.0, hostDeviceId: host, hostName: "Cloud computer",
                state: item.4 == .stopped ? "stopped" : item.4 == .creating ? "provisioning" : "ready", machine: "default",
                vcpu: 4, memoryGb: 8, createdAt: millis(started), error: nil, seconds: Double(900 * (index + 1)), run: nil, ports: []
            ))
        }
        return edge
    }

    /// The billing session's transcript: the agent ran things in its sandbox.
    private static func addTranscript(_ workspace: Workspace, now: Date, several: Bool = false) {
        let created = millis(now.addingTimeInterval(-90 * 60))
        func tool(_ id: String, _ kind: SandboxToolKind, _ detail: String, command: String? = nil, failed: Bool = false, sandbox: String? = nil) -> ToolLine {
            ToolLine(
                id: id, verb: .sandbox, subject: detail, detail: nil, failed: failed,
                sandbox: SandboxToolLine(
                    tool: kind, detail: detail, command: command, messageID: "a-sbx", createdAt: created, failed: failed,
                    key: "a-sbx/\(id)", sandbox: sandbox
                )
            )
        }
        workspace.transcripts["cloud-billing", default: []] += [
            .user(id: "u-sbx", text: "Run the whole test suite in the sandbox, and start the dev server so I can click through the new checkout."),
            .tools(id: "t-sbx1", lines: [
                tool("p1", .run, "cargo test -p billing --test e2e", command: "cargo test -p billing --test e2e"),
                tool("p2", .run, "cargo test -p billing webhooks::", command: "cargo test -p billing webhooks::"),
                ToolLine(id: "p3", verb: .edited, subject: "src/billing/webhooks.rs", detail: nil, additions: 4, deletions: 1),
                tool("p4", .run, "cargo build --release -p billing", command: "cargo build --release -p billing"),
                tool("p5", .run, "npm run dev -- --port 3000", command: "npm run dev -- --port 3000"),
                tool("p6", .expose, "expose port 3000"),
                tool("p7", .run, "cargo test --workspace --all-features", command: "cargo test --workspace --all-features"),
                tool("p8", .run, "cargo test --features gpu", command: "cargo test --features gpu", failed: true),
            ] + (several ? [
                tool("p9", .run, "cargo build --release --target aarch64-unknown-linux-gnu", command: "cargo build --release --target aarch64-unknown-linux-gnu", sandbox: "arm64"),
                tool("p10", .run, "cargo test --workspace -- --partition hash:2/2", command: "cargo test --workspace -- --partition hash:2/2", sandbox: "shard-2"),
            ] : [])),
            .assistant(id: "a-sbx2", text: "The e2e suite timed out once on the sandbox’s old size, so I moved it to 8 cores; the webhook tests found a missing retry header, which I fixed. The dev server is up at the public link in the sandbox. The full workspace run is going now."),
        ]
    }

    /// Output lines for a run, with colours as cargo prints them.
    static func output(_ runID: String, lines count: Int) -> String {
        var out = ""
        for i in 0 ..< count {
            switch i % 7 {
            case 0: out += "\u{1b}[1m\u{1b}[32m   Compiling\u{1b}[0m billing v0.4.\(i % 10) (/work/crates/billing)\n"
            case 1: out += "running 24 tests\n"
            case 2: out += "test webhooks::v2::accepts_signed_events ... \u{1b}[32mok\u{1b}[0m\n"
            case 3: out += "test webhooks::v2::rejects_replayed_events_after_the_window_closes_and_logs_the_delivery_id ... \u{1b}[32mok\u{1b}[0m\n"
            case 4: out += "test ledger::rounding::half_even_on_three_decimal_currencies ... \u{1b}[32mok\u{1b}[0m\n"
            case 5: out += "test invoices::pdf::renders_line_items_in_order ... \u{1b}[32mok\u{1b}[0m\n"
            default: out += "\u{1b}[1m\u{1b}[32m    Finished\u{1b}[0m `test` profile [unoptimized + debuginfo] target(s) in \(12 + i % 9).4\(i % 10)s\n"
            }
        }
        return out
    }
}

// MARK: The demo's calls

extension DemoBackend: SandboxBackend {
    func sandboxRuns(threadID: String, sandbox name: String?, in workspace: Workspace) async throws -> SandboxRuns {
        try await pause(0.4)
        guard let session = workspace.sandbox.records[threadID] else { return SandboxRuns(sandbox: nil, hoursUsed: nil, runs: []) }
        if !workspace.sandboxHostReachable(threadID) { throw LiveError("The computer is asleep.") }
        // Asked by name: that one alone (the host's answer); else the first,
        // with the named ones beside it.
        if let name {
            let one = sandboxPick(record: session, name: name)
            return SandboxRuns(sandbox: one, hoursUsed: one.seconds / 3600, runs: one.runs)
        }
        let record = session
        let runs = threadID == "cloud-billing" && !record.runs.isEmpty
            ? DemoSandbox.billingRuns(now: .now, live: record.state == .running, scenario: DemoSandbox.scenario).map { run in
                var run = run
                run.startedAt = record.runs.first { $0.id == run.id }?.startedAt ?? run.startedAt
                run.endedAt = record.runs.first { $0.id == run.id }?.endedAt ?? run.endedAt
                return run
            }
            : record.runs
        return SandboxRuns(sandbox: record, hoursUsed: record.seconds / 3600, runs: runs)
    }

    func sandboxOutput(threadID: String, runID: String, offset: UInt64, limit: UInt64, fromEnd: Bool, in workspace: Workspace) async throws -> SandboxOutputPage {
        try await pause(0.3)
        let live = workspace.sandboxRun(threadID, runID: runID)?.run.endedAt == nil
        let text = DemoSandbox.output(runID, lines: live ? 60 : 2_000)
        let bytes = Array(text.utf8)
        // The demo's output is ASCII, so a byte offset never cuts a character.
        let start = fromEnd ? max(0, bytes.count - Int(limit)) : Int(offset)
        let from = min(start, bytes.count)
        let to = min(bytes.count, from + Int(limit))
        return SandboxOutputPage(
            runId: runID, data: String(decoding: bytes[from ..< to], as: UTF8.self), offset: UInt64(from), nextOffset: UInt64(to),
            total: UInt64(bytes.count), done: !live && to == bytes.count, exitCode: live ? nil : 0, live: live
        )
    }

    func watchSandboxRun(
        threadID: String, runID: String, offset: UInt64, in workspace: Workspace,
        onItem: @escaping @MainActor (SandboxWatchItem) -> Void, onDown: @escaping @MainActor (String?) -> Void
    ) -> SandboxWatch {
        let task = Task { @MainActor [self] in
            var at = offset
            for i in 0 ..< 40 {
                try? await pause(0.8)
                if Task.isCancelled { return }
                let line = "test ledger::case_\(i) ... \u{1b}[32mok\u{1b}[0m\n"
                let next = at + UInt64(line.utf8.count)
                onItem(.output(offset: at, data: line, nextOffset: next))
                at = next
                if speedIsZero { return }
            }
        }
        return SandboxWatch { task.cancel() }
    }

    func stopSandboxRun(threadID: String, runID: String, in workspace: Workspace) async throws -> SandboxRunInfo {
        try await pause(1)
        // Whichever of the session's sandboxes runs it.
        guard let record = workspace.sandbox.records[threadID],
              let owner = sandboxAll(record: record).first(where: { $0.runs.contains { $0.id == runID } }),
              var run = owner.runs.first(where: { $0.id == runID }) else {
            throw WorkspaceError.notFound
        }
        run.endedAt = DemoSandbox.millis(.now)
        run.stopped = true
        let ended = run
        DemoSandbox.change(threadID, owner.name, in: workspace) { record in
            record.runs = record.runs.map { $0.id == runID ? ended : $0 }
            record.run = ended
            record.state = .idle
        }
        return run
    }

    func sandboxPatch(threadID: String, sandbox name: String?, apply: Bool, in workspace: Workspace) async throws {
        try await pause(1)
        DemoSandbox.change(threadID, name, in: workspace) { $0.heldPatch = nil }
    }

    func releaseSandbox(threadID: String, sandbox name: String?, delete: Bool, in workspace: Workspace) async throws {
        try await pause(1.2)
        if delete {
            // A deleted sandbox's record stays a day, saying so (§10.3).
            DemoSandbox.change(threadID, name, in: workspace) { $0 = DemoSandbox.deleted($0) }
            workspace.sandbox.details[workspace.sandboxKey(threadID, name)] = nil
        } else {
            DemoSandbox.change(threadID, name, in: workspace) { record in
                record.state = .stopped
                record.ports = []
            }
        }
    }

    func sandboxSettings(deviceID: String, in workspace: Workspace) async throws -> SandboxSettings {
        SandboxSettings(enabled: true, localSessions: false)
    }

    func setSandboxSettings(deviceID: String, enabled: Bool, in workspace: Workspace) async throws -> SandboxSettings {
        try await pause(0.5)
        return SandboxSettings(enabled: enabled, localSessions: false)
    }

    func accountSandbox(_ action: SandboxEdgeAction, id: String, in workspace: Workspace) async throws {
        try await pause(1.5)
        guard var list = workspace.sandbox.account, let index = list.sandboxes.firstIndex(where: { $0.id == id }) else { return }
        switch action {
        case .start:
            if let refusal = cloudUse.refusal(workspace) { throw LiveError(refusal) }
            list.sandboxes[index].state = "ready"
        case .stop: list.sandboxes[index].state = "stopped"
        case .delete: list.sandboxes.remove(at: index)
        }
        workspace.sandbox.account = list
        cloudUse.publish(workspace)
        for (session, record) in workspace.sandbox.records {
            guard let one = sandboxAll(record: record).first(where: { $0.sandboxId == id }) else { continue }
            DemoSandbox.change(session, one.name, in: workspace) { record in
                record = action == .delete ? DemoSandbox.deleted(record) : record
                if action != .delete { record.state = action == .start ? .idle : .stopped }
            }
        }
    }

    func refreshAccountSandboxes(in workspace: Workspace) async {}
}
