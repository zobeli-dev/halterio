package dev.halterio.android.model

import dev.halterio.android.link.ffi.AccountSandboxes
import dev.halterio.android.link.ffi.EdgeSandbox
import dev.halterio.android.link.ffi.EdgeSandboxRun
import dev.halterio.android.link.ffi.SandboxFile
import dev.halterio.android.link.ffi.SandboxHeld
import dev.halterio.android.link.ffi.SandboxOutputPage
import dev.halterio.android.link.ffi.SandboxPatch
import dev.halterio.android.link.ffi.SandboxPortInfo
import dev.halterio.android.link.ffi.SandboxRecord
import dev.halterio.android.link.ffi.SandboxRunInfo
import dev.halterio.android.link.ffi.SandboxRuns
import dev.halterio.android.link.ffi.SandboxSettings
import dev.halterio.android.link.ffi.SandboxState
import dev.halterio.android.link.ffi.SandboxToolKind
import dev.halterio.android.link.ffi.SandboxWatchItem
import dev.halterio.android.link.ffi.cloudAgentMaximumText
import dev.halterio.android.link.ffi.sandboxAll
import dev.halterio.android.link.ffi.sandboxPick
import kotlinx.coroutines.CoroutineScope
import kotlinx.coroutines.delay
import kotlinx.coroutines.launch
import java.time.Instant

/**
 * The demo's Cloud sandboxes (the `sandbox…` screens), the same as the iOS demo's:
 * the running Cloud computer's billing session has a sandbox running `cargo test`,
 * the asleep one's session has one as it last reported, and the edge lists one
 * more whose session the phone can't see. `Busy` adds eleven more sessions on the
 * Cloud computer for its busy page (12 agents, 8 sandboxes); `Several` gives the
 * billing session two more sandboxes its agent added by name.
 */
object DemoSandbox {
    enum class Scenario { Running, Creating, Starting, Syncing, Ready, Stopped, Error, Held, Busy, Deleted, Safety, ReadOnly, Several }

    /** Sandboxes that run at once, and that one session may have, at an edge from before "How agents use Cloud" ([DemoCloudUse]). */
    const val LIMIT = 16u
    const val SESSION_LIMIT = 8u

    /** The host's words (crates/engine/src/cloud_sandbox). */
    const val FOLDER_CHANGED = "The folder changed while it ran."
    const val READ_ONLY = "This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed."
    const val HELD_FOR_SAFETY = "Held for safety: a symbolic link (config/current); a file inside .git (.git/hooks/pre-push). Nothing was applied."
    const val DELETED = "The sandbox was deleted (on another device, or by Halterio Cloud after a long stop). The next run makes a new one."

    private val files = listOf("src/billing/webhooks.rs", "Cargo.lock", "migrations/0042_v2_events.sql")

    fun run(
        id: String, command: String, started: Instant, seconds: Double? = null, exit: Int? = null,
        timedOut: Boolean = false, stopped: Boolean = false, background: Boolean = false, changed: UInt = 0u,
        patch: SandboxPatch? = null, cores: UInt = 8u, tail: String = "",
        heldReason: String? = null, heldForSafety: Boolean = false, executables: List<String> = emptyList(), leftovers: Boolean = false,
    ): SandboxRunInfo {
        val start = started.toEpochMilli()
        return SandboxRunInfo(
            id = id, command = command, background = background, startedAt = start,
            endedAt = seconds?.let { start + (it * 1000).toLong() }, exitCode = exit, timedOut = timedOut, stopped = stopped,
            durationMs = seconds?.let { (it * 1000).toLong().toULong() }, changedFiles = changed, patch = patch, cores = cores,
            full = true, cwd = "", outputBytes = tail.length.toULong(), tail = tail,
            files = (0 until changed.toInt()).map { SandboxFile(files[it % 3], if (it == 2) "added" else "modified", false) },
            heldReason = heldReason, heldForSafety = heldForSafety, executables = executables, stoppedLeftovers = leftovers,
        )
    }

    /**
     * The billing session's runs, newest first: one going, then how the earlier ones went.
     * The release build made a script executable and left a process running; in the held
     * scenarios its changes are the held ones, and in a Read only session none came back.
     */
    fun billingRuns(now: Instant, live: Boolean, scenario: Scenario = Scenario.Running): List<SandboxRunInfo> = buildList {
        if (live) add(run("r-7c1e", "cargo test --workspace --all-features", now.minusSeconds(4 * 60 + 12)))
        add(run("r-6b0d", "npm run dev -- --port 3000", now.minusSeconds(40 * 60), seconds = 31 * 60.0, stopped = true, background = true, patch = SandboxPatch.SKIPPED))
        val (changed, patch, reason) = when (scenario) {
            Scenario.Held -> Triple(3u, SandboxPatch.HELD, FOLDER_CHANGED)
            Scenario.Safety -> Triple(3u, SandboxPatch.HELD, HELD_FOR_SAFETY)
            Scenario.ReadOnly -> Triple(1u, SandboxPatch.SKIPPED, READ_ONLY)
            else -> Triple(1u, SandboxPatch.APPLIED, null)
        }
        add(run(
            "r-5a9c", "cargo build --release -p billing", now.minusSeconds(52 * 60), seconds = 161.0, exit = 0, changed = changed, patch = patch, cores = 4u,
            heldReason = reason, heldForSafety = scenario == Scenario.Safety, executables = listOf("scripts/migrate.sh"), leftovers = true,
        ))
        add(run("r-4f8b", "cargo test -p billing webhooks::", now.minusSeconds(58 * 60), seconds = 48.0, exit = 101))
        add(run("r-3e7a", "cargo test -p billing --test e2e", now.minusSeconds(75 * 60), seconds = 600.0, timedOut = true))
    }

    /** The record's form of a run: a count of files, no tail. */
    fun summary(run: SandboxRunInfo) = run.copy(full = false, tail = "", files = emptyList(), outputBytes = 0uL, executables = emptyList(), stoppedLeftovers = false)

    fun billing(scenario: Scenario, hostId: String, now: Instant): SandboxRecord {
        val live = scenario == Scenario.Running || scenario == Scenario.Busy || scenario == Scenario.Several
        val runs = billingRuns(now, live, scenario)
        val state = when (scenario) {
            Scenario.Running, Scenario.Busy, Scenario.Several -> SandboxState.RUNNING
            Scenario.Creating -> SandboxState.CREATING
            Scenario.Starting -> SandboxState.STARTING
            Scenario.Syncing -> SandboxState.SYNCING
            Scenario.Ready, Scenario.Held, Scenario.Safety, Scenario.ReadOnly -> SandboxState.IDLE
            Scenario.Stopped -> SandboxState.STOPPED
            Scenario.Error -> SandboxState.ERROR
            Scenario.Deleted -> SandboxState.DELETED
        }
        val message = when (scenario) {
            Scenario.Syncing -> "Sending the session’s files and history (38 MB)"
            Scenario.Error -> cloudAgentMaximumText(4u)
            Scenario.Deleted -> DELETED
            else -> null
        }
        val fresh = scenario == Scenario.Creating || scenario == Scenario.Error
        val links = scenario in setOf(Scenario.Running, Scenario.Ready, Scenario.Held, Scenario.Safety, Scenario.Busy, Scenario.Several)
        return SandboxRecord(
            sessionId = "cloud-billing", sandboxId = if (scenario == Scenario.Error) null else "sb-5b0f3c2e",
            hostDeviceId = hostId, state = state, rawState = state.name.lowercase(), message = message,
            machine = "large", cores = 8u, memoryGb = 16.0,
            run = if (fresh) null else runs.first(), runs = if (fresh) emptyList() else runs.map(::summary),
            liveRuns = 0u,
            ports = if (links) listOf(
                SandboxPortInfo(3000u, "https://box-node-982dcf1c2436f2b6-3000.on.boat.dev"),
                SandboxPortInfo(8080u, "https://box-node-982dcf1c2436f2b6-8080.on.boat.dev"),
            ) else emptyList(),
            seconds = if (fresh) 0.0 else 5400.0,
            heldPatch = if (scenario == Scenario.Held || scenario == Scenario.Safety) SandboxHeld(
                "r-5a9c",
                listOf(SandboxFile(files[0], "modified", false), SandboxFile(files[1], "modified", false), SandboxFile(files[2], "added", false)),
                now.minusSeconds(50 * 60).toEpochMilli(),
            ) else null,
            updatedAt = now.toEpochMilli(),
            others = if (scenario == Scenario.Several) named(hostId, now) else emptyList(),
        )
    }

    /** The `Several` scenario's sandboxes the billing session's agent added by name: a second test shard running, and an arm64 build asleep. */
    fun named(hostId: String, now: Instant): List<SandboxRecord> {
        val shard = run("r-8d2f", "cargo test --workspace -- --partition hash:2/2", now.minusSeconds(3 * 60 + 40))
        val arm = run("r-81a0", "cargo build --release --target aarch64-unknown-linux-gnu", now.minusSeconds(35 * 60), seconds = 372.0, exit = 0, cores = 4u)
        return listOf(
            SandboxRecord(
                "cloud-billing", "sb-7e21a9d0", hostId, SandboxState.RUNNING, "running", null, "large", 8u, 16.0,
                summary(shard), listOf(summary(shard)), 0u, emptyList(), 1500.0, null, now.toEpochMilli(), name = "shard-2",
            ),
            SandboxRecord(
                "cloud-billing", "sb-3c90f4b2", hostId, SandboxState.STOPPED, "stopped", null, "default", 4u, 8.0,
                summary(arm), listOf(summary(arm)), 0u, emptyList(), 900.0, null, now.minusSeconds(20 * 60).toEpochMilli(), name = "arm64",
            ),
        )
    }

    /** A record once its sandbox is deleted: the host keeps it a day with why. */
    fun deleted(record: SandboxRecord) = record.copy(
        state = SandboxState.DELETED, rawState = "deleted", message = DELETED, ports = emptyList(), heldPatch = null,
        liveRuns = 0u, updatedAt = Instant.now().toEpochMilli(),
    )

    /** The scenario last put in, for the host's runs the demo answers with. */
    var scenario = Scenario.Running
        private set

    /** Put the scenario into the signed-in demo. */
    fun apply(scenario: Scenario, workspace: Workspace, now: Instant) {
        this.scenario = scenario
        val billing = workspace.thread("cloud-billing") ?: return
        val host = billing.computerId ?: billing.hostId
        // The sandbox demo includes a host that explicitly lets the phone change sandbox settings.
        workspace.hosts = workspace.hosts.map {
            if (it.id == host && it.isCloudComputer) it.copy(scopes = (it.scopes + Scope.Admin).distinct(), scopeSource = ScopeSource.Host) else it
        }
        val flakyRun = summary(run("r-2d1f", "npx playwright test checkout --repeat-each 200", now.minusSeconds(5 * 3600), cores = 4u))
        val records = mutableMapOf(
            "cloud-billing" to billing(scenario, host, now),
            // The asleep computer's session: its sandbox as it last reported, running a long test.
            "cloud-flaky" to SandboxRecord(
                "cloud-flaky", "sb-91aa07d4", "cloud-2", SandboxState.RUNNING, "running", null, "default", 4u, 8.0,
                flakyRun, listOf(flakyRun), 0u, emptyList(), 3600 * 2.2, null, now.minusSeconds(5 * 3600).toEpochMilli(),
            ),
        )
        val edge = mutableListOf<EdgeSandbox>()
        // The edge lists no deleted sandbox: only the record says so, for a day.
        if (scenario != Scenario.Deleted) edge += EdgeSandbox(
                "sb-5b0f3c2e", "cloud-billing", billing.title, host, "Cloud computer",
                when (scenario) { Scenario.Stopped -> "stopped"; Scenario.Creating -> "provisioning"; else -> "ready" }, "large",
                8u, 16.0, now.minusSeconds(3 * 3600).toEpochMilli(), null, 5400.0, null, emptyList(),
            )
        edge += listOf(
            EdgeSandbox(
                "sb-91aa07d4", "cloud-flaky", "Find the flaky checkout test", "cloud-2", "Cloud computer 2", "stopped", "default",
                4u, 8.0, now.minusSeconds(6 * 3600).toEpochMilli(), null, 3600 * 2.2, null, emptyList(),
            ),
            EdgeSandbox(
                "sb-e04c81b9", "s-attic-ci", "Fix the CI cache", "attic", "Attic", "ready", "default", 4u, 8.0,
                now.minusSeconds(2 * 3600).toEpochMilli(), null, 3600 * 0.7,
                EdgeSandboxRun("r-0a1b", "pnpm test --filter api", now.minusSeconds(90).toEpochMilli(), null, null), emptyList(),
            ),
        )
        if (scenario == Scenario.Several) {
            named(host, now).forEachIndexed { index, one ->
                edge.add(
                    index + 1,
                    EdgeSandbox(
                        one.sandboxId ?: "", "cloud-billing", billing.title, host, "Cloud computer",
                        if (one.state == SandboxState.STOPPED) "stopped" else "ready", one.machine ?: "default",
                        one.cores ?: 4u, one.memoryGb ?: 8.0, now.minusSeconds(40 * 60).toEpochMilli(), null, one.seconds,
                        null, emptyList(), name = one.name,
                    ),
                )
            }
        }
        if (scenario == Scenario.Busy) edge += busy(workspace, billing, host, now, records)
        val running = edge.count { it.state in setOf("ready", "starting", "provisioning") }
        workspace.sandbox = workspace.sandbox.copy(
            records = records,
            account = AccountSandboxes(edge, LIMIT, running.toUInt(), true, sessionLimit = SESSION_LIMIT),
        )
        (workspace.backend as? DemoBackend)?.cloudUse?.publish(workspace)
        addTranscript(workspace, now, several = scenario == Scenario.Several)
    }

    /** Eleven more sessions on the Cloud computer: twelve agents with the billing session, eight sandboxes between them. */
    private fun busy(
        workspace: Workspace, billing: ThreadSummary, host: String, now: Instant, records: MutableMap<String, SandboxRecord>,
    ): List<EdgeSandbox> {
        data class Work(val title: String, val slug: String, val indicator: ChatIndicator, val command: String?, val state: SandboxState)
        val work = listOf(
            Work("Speed up the invoice PDF export", "invoices", ChatIndicator.Working, "cargo bench -p pdf", SandboxState.RUNNING),
            Work("Add retries to the Stripe client", "stripe", ChatIndicator.Working, "cargo test -p stripe-client", SandboxState.RUNNING),
            Work("Port the tax tables to 2027", "tax", ChatIndicator.AwaitingInput, null, SandboxState.IDLE),
            Work("Dedupe webhook deliveries", "dedupe", ChatIndicator.Working, "cargo test -p billing dedupe::", SandboxState.RUNNING),
            Work("Profile the ledger query", "ledger", ChatIndicator.Working, "cargo flamegraph --bin ledger", SandboxState.SYNCING),
            Work("Write the refunds runbook", "runbook", ChatIndicator.Working, null, SandboxState.STOPPED),
            Work("Bump the Rust toolchain", "toolchain", ChatIndicator.AwaitingInput, "cargo build --workspace", SandboxState.CREATING),
            Work("Upgrade sqlx to 0.9", "sqlx", ChatIndicator.Working, null, SandboxState.STOPPED),
            Work("Check the currency rounding", "rounding", ChatIndicator.Working, null, SandboxState.STOPPED),
            Work("Draft the billing changelog", "changelog", ChatIndicator.AwaitingInput, null, SandboxState.STOPPED),
            Work("Tidy the test fixtures", "fixtures", ChatIndicator.Working, null, SandboxState.STOPPED),
        )
        val edge = mutableListOf<EdgeSandbox>()
        val added = work.mapIndexed { index, item ->
            billing.copy(
                id = "busy-${item.slug}", title = item.title, branch = "halterio/${item.slug}", additions = 0, deletions = 0,
                indicator = item.indicator, activity = null, updatedAt = now.minusSeconds(60L * (index + 1)),
                pending = null, pullRequest = null, pullRequestUrl = null,
            )
        }
        workspace.threads = workspace.threads + added
        work.take(7).forEachIndexed { index, item ->
            val id = "busy-${item.slug}"
            val live = item.state == SandboxState.RUNNING
            val started = now.minusSeconds(30L * (index + 2))
            records[id] = SandboxRecord(
                id, "sb-${item.slug}", host, item.state, item.state.name.lowercase(),
                if (item.state == SandboxState.SYNCING) "Sending the session’s files" else null, "default", 4u, 8.0,
                item.command?.let { summary(run("r-${item.slug}", it, started, seconds = if (live) null else 30.0, exit = if (live) null else 0, cores = 4u)) },
                emptyList(), 0u, emptyList(), 900.0 * (index + 1), null, now.toEpochMilli(),
            )
            edge += EdgeSandbox(
                "sb-${item.slug}", id, item.title, host, "Cloud computer",
                when (item.state) { SandboxState.STOPPED -> "stopped"; SandboxState.CREATING -> "provisioning"; else -> "ready" },
                "default", 4u, 8.0, started.toEpochMilli(), null, 900.0 * (index + 1), null, emptyList(),
            )
        }
        return edge
    }

    /** The billing session's transcript: the agent ran things in its sandbox. */
    private fun addTranscript(workspace: Workspace, now: Instant, several: Boolean = false) {
        val created = now.minusSeconds(90 * 60).toEpochMilli()
        fun tool(id: String, kind: SandboxToolKind, detail: String, command: String? = null, failed: Boolean = false, sandbox: String? = null) = ToolLine(
            id, ToolLine.Verb.Sandbox, detail, failed = failed,
            sandbox = SandboxToolLine(kind, detail, command, "a-sbx", created, failed, "a-sbx/$id", sandbox),
        )
        val run = SandboxToolKind.RUN
        workspace.transcripts = workspace.transcripts + ("cloud-billing" to workspace.transcripts["cloud-billing"].orEmpty() + listOf(
            TranscriptEntry.User("u-sbx", "Run the whole test suite in the sandbox, and start the dev server so I can click through the new checkout."),
            TranscriptEntry.Tools("t-sbx1", listOf(
                tool("p1", run, "cargo test -p billing --test e2e", "cargo test -p billing --test e2e"),
                tool("p2", run, "cargo test -p billing webhooks::", "cargo test -p billing webhooks::"),
                ToolLine("p3", ToolLine.Verb.Edited, "src/billing/webhooks.rs", additions = 4, deletions = 1),
                tool("p4", run, "cargo build --release -p billing", "cargo build --release -p billing"),
                tool("p5", run, "npm run dev -- --port 3000", "npm run dev -- --port 3000"),
                tool("p6", SandboxToolKind.EXPOSE, "expose port 3000"),
                tool("p7", run, "cargo test --workspace --all-features", "cargo test --workspace --all-features"),
                tool("p8", run, "cargo test --features gpu", "cargo test --features gpu", failed = true),
            ) + if (several) listOf(
                tool("p9", run, "cargo build --release --target aarch64-unknown-linux-gnu", "cargo build --release --target aarch64-unknown-linux-gnu", sandbox = "arm64"),
                tool("p10", run, "cargo test --workspace -- --partition hash:2/2", "cargo test --workspace -- --partition hash:2/2", sandbox = "shard-2"),
            ) else emptyList()),
            TranscriptEntry.Assistant(
                "a-sbx2",
                "The e2e suite timed out once on the sandbox’s old size, so I moved it to 8 cores; the webhook tests found a missing retry header, which I fixed. The dev server is up at the public link in the sandbox. The full workspace run is going now.",
            ),
        ))
    }

    /** Output lines for a run, with colours as cargo prints them. */
    fun output(lines: Int): String = buildString {
        for (i in 0 until lines) {
            append(
                when (i % 7) {
                    0 -> "\u001b[1m\u001b[32m   Compiling\u001b[0m billing v0.4.${i % 10} (/work/crates/billing)\n"
                    1 -> "running 24 tests\n"
                    2 -> "test webhooks::v2::accepts_signed_events ... \u001b[32mok\u001b[0m\n"
                    3 -> "test webhooks::v2::rejects_replayed_events_after_the_window_closes_and_logs_the_delivery_id ... \u001b[32mok\u001b[0m\n"
                    4 -> "test ledger::rounding::half_even_on_three_decimal_currencies ... \u001b[32mok\u001b[0m\n"
                    5 -> "test invoices::pdf::renders_line_items_in_order ... \u001b[32mok\u001b[0m\n"
                    else -> "\u001b[1m\u001b[32m    Finished\u001b[0m `test` profile [unoptimized + debuginfo] target(s) in ${12 + i % 9}.4${i % 10}s\n"
                },
            )
        }
    }
}

/** The demo's sandbox calls: scripted, in the store. */
class DemoSandboxes(private val speed: Double, private val scope: CoroutineScope, private val cloudUse: DemoCloudUse) : SandboxBackend {
    private suspend fun pause(seconds: Double) {
        if (speed <= 0) return
        delay((seconds * speed * 1000).toLong())
    }

    private fun Workspace.change(threadId: String, edit: (SandboxRecord) -> SandboxRecord?) {
        val record = sandbox.records[threadId] ?: return
        val next = edit(record)
        sandbox = sandbox.copy(records = if (next == null) sandbox.records - threadId else sandbox.records + (threadId to next))
    }

    /** Change one of a session's sandboxes (null: its first), as its host would write it. */
    private fun Workspace.change(threadId: String, name: String?, edit: (SandboxRecord) -> SandboxRecord) = change(threadId) { record ->
        val now = Instant.now().toEpochMilli()
        if (record.name == name) {
            edit(record).copy(updatedAt = now)
        } else {
            record.copy(others = record.others.map { if (it.name == name) edit(it).copy(updatedAt = now) else it })
        }
    }

    override suspend fun sandboxRuns(threadId: String, sandbox: String?, workspace: Workspace): SandboxRuns {
        pause(0.4)
        val session = workspace.sandbox.records[threadId] ?: return SandboxRuns(null, null, emptyList())
        if (!workspace.sandboxHostReachable(threadId)) throw WorkspaceException("The computer is asleep.")
        // Asked by name: that one alone (the host's answer); else the first, with the named ones beside it.
        if (sandbox != null) {
            val one = sandboxPick(session, sandbox)
            return SandboxRuns(one, one.seconds / 3600, one.runs)
        }
        val record = session
        val runs = if (threadId == "cloud-billing" && record.runs.isNotEmpty()) {
            DemoSandbox.billingRuns(Instant.now(), record.state == SandboxState.RUNNING, DemoSandbox.scenario).map { run ->
                val kept = record.runs.firstOrNull { it.id == run.id }
                run.copy(startedAt = kept?.startedAt ?: run.startedAt, endedAt = kept?.endedAt ?: run.endedAt)
            }
        } else {
            record.runs
        }
        return SandboxRuns(record, record.seconds / 3600, runs)
    }

    override suspend fun sandboxOutput(
        threadId: String, runId: String, offset: ULong, limit: ULong, workspace: Workspace, fromEnd: Boolean,
    ): SandboxOutputPage {
        pause(0.3)
        val live = workspace.sandboxRun(threadId, runId)?.first?.endedAt == null
        val bytes = DemoSandbox.output(if (live) 60 else 2_000).toByteArray(Charsets.UTF_8)
        // The demo's output is ASCII, so a byte offset never cuts a character.
        val start = if (fromEnd) maxOf(0L, bytes.size.toLong() - limit.toLong()) else offset.toLong()
        val from = minOf(start, bytes.size.toLong()).toInt()
        val to = minOf(bytes.size.toLong(), from + limit.toLong()).toInt()
        return SandboxOutputPage(
            runId, String(bytes, from, to - from, Charsets.UTF_8), from.toULong(), to.toULong(), bytes.size.toULong(),
            !live && to == bytes.size, if (live) null else 0, live,
        )
    }

    override fun watchSandboxRun(
        threadId: String, runId: String, offset: ULong, workspace: Workspace,
        onItem: (SandboxWatchItem) -> Unit, onDown: (String?) -> Unit,
    ): SandboxWatch {
        val job = scope.launch {
            var at = offset
            for (i in 0 until 40) {
                pause(0.8)
                val line = "test ledger::case_$i ... \u001b[32mok\u001b[0m\n"
                val next = at + line.toByteArray(Charsets.UTF_8).size.toULong()
                onItem(SandboxWatchItem.Output(at, line, next))
                at = next
                if (speed <= 0) return@launch
            }
        }
        return SandboxWatch { job.cancel() }
    }

    override suspend fun stopSandboxRun(threadId: String, runId: String, workspace: Workspace): SandboxRunInfo {
        pause(1.0)
        val record = workspace.sandbox.records[threadId] ?: throw WorkspaceException.notFound
        // Whichever of the session's sandboxes runs it.
        val owner = sandboxAll(record).firstOrNull { one -> one.runs.any { it.id == runId } } ?: throw WorkspaceException.notFound
        val run = owner.runs.first { it.id == runId }.copy(endedAt = Instant.now().toEpochMilli(), stopped = true)
        workspace.change(threadId, owner.name) {
            it.copy(runs = it.runs.map { r -> if (r.id == runId) run else r }, run = run, state = SandboxState.IDLE)
        }
        return run
    }

    override suspend fun sandboxPatch(threadId: String, sandbox: String?, apply: Boolean, workspace: Workspace) {
        pause(1.0)
        workspace.change(threadId, sandbox) { it.copy(heldPatch = null) }
    }

    override suspend fun releaseSandbox(threadId: String, sandbox: String?, delete: Boolean, workspace: Workspace) {
        pause(1.2)
        // A deleted sandbox's record stays a day, saying so (§10.3).
        workspace.change(threadId, sandbox) {
            if (delete) DemoSandbox.deleted(it) else it.copy(state = SandboxState.STOPPED, ports = emptyList())
        }
        if (delete) workspace.sandbox = workspace.sandbox.copy(details = workspace.sandbox.details - sandboxKey(threadId, sandbox))
    }

    override suspend fun sandboxSettings(deviceId: String, workspace: Workspace) = SandboxSettings(true, false)

    override suspend fun setSandboxSettings(deviceId: String, enabled: Boolean, workspace: Workspace): SandboxSettings {
        pause(0.5)
        return SandboxSettings(enabled, false)
    }

    override suspend fun accountSandbox(action: SandboxEdgeAction, id: String, workspace: Workspace) {
        pause(1.5)
        val list = workspace.sandbox.account ?: return
        if (action == SandboxEdgeAction.Start) cloudUse.refusal(workspace)?.let { throw WorkspaceException(it) }
        val sandboxes = when (action) {
            SandboxEdgeAction.Delete -> list.sandboxes.filter { it.id != id }
            else -> list.sandboxes.map { if (it.id == id) it.copy(state = if (action == SandboxEdgeAction.Start) "ready" else "stopped") else it }
        }
        workspace.sandbox = workspace.sandbox.copy(account = list.copy(sandboxes = sandboxes))
        cloudUse.publish(workspace)
        val (session, one) = workspace.sandbox.records.entries.firstNotNullOfOrNull { (session, record) ->
            sandboxAll(record).firstOrNull { it.sandboxId == id }?.let { session to it }
        } ?: return
        workspace.change(session, one.name) {
            when (action) {
                SandboxEdgeAction.Delete -> DemoSandbox.deleted(it)
                SandboxEdgeAction.Start -> it.copy(state = SandboxState.IDLE)
                SandboxEdgeAction.Stop -> it.copy(state = SandboxState.STOPPED)
            }
        }
    }

    override suspend fun refreshAccountSandboxes(workspace: Workspace) {}
}
