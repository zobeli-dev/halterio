// The demo's Cloud sandboxes (docs/design/cloud-sandboxes.md §10): records on sessions,
// the runs behind them with their output, and what the edge lists for the account.
//
// `?demoSandbox=` picks a seed:
//   (none given)  a few: the Cloud benchmark session runs one (its transcript calls
//                 `sandbox_run` in every outcome), the relay session's is ready, the audit
//                 session's stopped, and the edge lists one whose session this app can't see.
//   `none`        no sandboxes, and nothing working on the Cloud computer: the quiet page.
//   `busy`        the account's one Cloud computer and a Linux workstation, twelve agents,
//                 thirteen sandboxes, 8 of the 16 awake. One session splits its end-to-end suite over three
//                 sandboxes (its first, `shard-3` and `shard-4`), and its transcript runs in
//                 each.
// `?demoSandboxState=` puts the benchmark session's sandbox in one state, for the line above
// the composer: creating, starting, syncing, running, background (two background runs as
// well), idle, stopped, error, held (changes waiting, the folder changed), heldSafety
// (changes held for safety: Drop only), deleted (deleted on another device; the record
// stays a day).
// The default seed also has an audit session that is Read only (its run's changes weren't
// brought back), a run that made a script executable, and one whose leftovers were stopped.

import { portsShown, type SessionSandbox, type SandboxRunSummary } from "../../../model/cloud-sandbox";
import type { Chat, CloudComputer, Device, Session, Space } from "../../../model/types";
import type { AccountSandbox, SandboxRun } from "../../apis/sandbox";
import { CLAUDE, CLOUD, CODEX, HOUR, MAC, MIN, S, SP_KESTREL_CLOUD, cfg } from "../data";

export type DemoSandboxSeed = "default" | "none" | "busy";
export const DEMO_SANDBOX_STATES = ["creating", "starting", "syncing", "running", "background", "idle", "stopped", "error", "held", "heldSafety", "deleted"] as const;
export type DemoSandboxState = (typeof DEMO_SANDBOX_STATES)[number];

/** `busy`'s desktop computer, which runs the heron-api sessions. */
export const WORKSTATION = "linux-5d0e7c21";
export const SP_HERON_WS = "sp-heron-ws";
/** `busy`'s session with several sandboxes (its first, `shard-3` and `shard-4`). */
export const BUSY_SHARDS = "b5000014-busy";
export const SHARD_COMMANDS = {
  first: "pnpm test:e2e --shard 2/4 --reporter=line",
  shard3: "pnpm test:e2e --shard 3/4 --reporter=line",
  shard4: "pnpm test:e2e --shard 4/4 --reporter=line",
} as const;

/** An older edge's caps (`?demoUse=old`): sandboxes at once, and how many one session may have. */
export const SANDBOX_LIMIT = 16;
export const SESSION_LIMIT = 8;

/** Where the host keeps one sandbox's runs (§3): the chat id for the first, `<chat id>~<name>` for a named one. */
export const slotKey = (chatId: string, name: string | undefined): string => (name === undefined ? chatId : `${chatId}~${name}`);

const ESC = "\u001b[";
const green = (s: string) => `${ESC}1;32m${s}${ESC}0m`;
const red = (s: string) => `${ESC}1;31m${s}${ESC}0m`;
const yellow = (s: string) => `${ESC}33m${s}${ESC}0m`;
const bold = (s: string) => `${ESC}1m${s}${ESC}0m`;

/** Run ids, by what they show. */
export const RUN = {
  benchLive: "r-1a2b3c4d",
  benchProfile: "r-0b3e9a11",
  testIngest: "r-4c7d2e90",
  devServer: "r-0f9e8d7c",
  release: "r-9e1f00aa",
  fixtures: "r-77aa66bb",
  verbose: "r-5d5d5d5d",
  relayTest: "r-31c0ffee",
  auditBuild: "r-a0d17b0d",
  shardFirst: "r-e2e00001",
  shard3: "r-e2e30001",
  shard4: "r-e2e40001",
} as const;

/** What the session's transcript's `sandbox_run` calls ran: commands match exactly. */
export const BENCH_COMMANDS = {
  profile: "cargo bench --bench ingest -- --profile-time 30",
  testIngest: "cargo test -p kestrel-ingest",
  devServer: "npm run dev -- --port 3000",
  release: "cargo build --release --all-targets",
  fixtures: "cargo run --bin gen-fixtures -- --out benches/fixtures",
  gpu: "python scripts/train_tokenizer.py --epochs 3",
  verbose: "cargo build -vv --workspace",
  live: "cargo bench --bench ingest",
} as const;

// ───────────────────────────── output ─────────────────────────────

/** Output for a run, by id: what `CloudSandboxOutput` pages through. */
export function runOutput(runId: string): string {
  switch (runId) {
    case RUN.benchLive:
      return benchLiveBacklog();
    case RUN.benchProfile:
      return [`   ${green("Compiling")} kestrel-ingest v0.9.0 (/home/halterio/kestrel/crates/ingest)`, `    ${green("Finished")} \`bench\` profile [optimized] target(s) in 41.20s`, `     ${green("Running")} benches/ingest.rs (target/release/deps/ingest-1f0c2d)`, "Benchmarking ingest/batch_1k: Warming up for 3.0000 s", "ingest/batch_1k  time:   [5.31 s 5.38 s 5.44 s]", "ingest/batch_10k time:   [53.1 s 53.8 s 54.6 s]", ""].join("\n");
    case RUN.testIngest:
      return [
        `   ${green("Compiling")} kestrel-ingest v0.9.0 (/home/halterio/kestrel/crates/ingest)`,
        `    ${green("Finished")} \`test\` profile [unoptimized + debuginfo] target(s) in 12.84s`,
        `     ${green("Running")} unittests src/lib.rs (target/debug/deps/kestrel_ingest-9a1b)`,
        "",
        "running 38 tests",
        ...Array.from({ length: 36 }, (_, i) => `test batch::tests::case_${String(i + 1).padStart(2, "0")} ... ${green("ok")}`),
        `test fixture::tests::shared_fixture_is_reused ... ${red("FAILED")}`,
        `test fixture::tests::fixture_drops_on_exit ... ${red("FAILED")}`,
        "",
        "failures:",
        "",
        "---- fixture::tests::shared_fixture_is_reused stdout ----",
        "thread 'fixture::tests::shared_fixture_is_reused' panicked at crates/ingest/src/fixture.rs:88:9:",
        "assertion `left == right` failed: the fixture was built twice",
        "  left: 2",
        " right: 1",
        "",
        `test result: ${red("FAILED")}. 36 passed; 2 failed; 0 ignored; 0 measured; 0 filtered out; finished in 0.42s`,
        "",
        `${red("error")}: test failed, to rerun pass \`-p kestrel-ingest --lib\``,
        "",
      ].join("\n");
    case RUN.devServer:
      return ["", "> kestrel-web@0.9.0 dev", "> vite --port 3000 --host 0.0.0.0", "", `  ${green("VITE v6.2.0")}  ready in 612 ms`, "", `  ➜  ${bold("Local")}:   http://localhost:3000/`, `  ➜  ${bold("Network")}: http://10.0.4.17:3000/`, "", `${yellow("Terminated")} (the run was stopped)`, ""].join("\n");
    case RUN.release:
      return [...Array.from({ length: 220 }, (_, i) => `   ${green("Compiling")} crate-${String(i + 1).padStart(3, "0")} v1.${i % 9}.${i % 4}`), `${yellow("warning")}: the run went past its 240 s limit and was stopped`, ""].join("\n");
    case RUN.fixtures:
      return [`    ${green("Finished")} \`dev\` profile [unoptimized + debuginfo] target(s) in 3.10s`, `     ${green("Running")} \`target/debug/gen-fixtures --out benches/fixtures\``, "wrote benches/fixtures/batch_1k.bin (1.2 MB)", "wrote benches/fixtures/batch_10k.bin (12 MB)", "wrote benches/fixtures/README.md", ""].join("\n");
    case RUN.verbose:
      return verboseLog();
    case RUN.relayTest:
      return [`     ${green("Running")} tests/reconnect.rs (target/debug/deps/reconnect-77ac)`, "", "running 12 tests", ...Array.from({ length: 12 }, (_, i) => `test reconnect_${i + 1} ... ${green("ok")}`), "", `test result: ${green("ok")}. 12 passed; 0 failed; 0 ignored; finished in 1.92s`, ""].join("\n");
    case RUN.shardFirst:
    case RUN.shard3:
    case RUN.shard4:
      return shardOutput(runId);
    case RUN.auditBuild:
      return [`    ${green("Finished")} \`release\` profile [optimized] target(s) in 2m 14s`, ""].join("\n");
    default:
      return `     ${green("Running")} ${runId}\n`;
  }
}

/** One shard of the end-to-end suite: a quarter of the specs each. */
function shardOutput(runId: string): string {
  const shard = runId === RUN.shard3 ? 3 : runId === RUN.shard4 ? 4 : 2;
  const specs = ["checkout", "ingest", "search", "settings", "sign-in", "uploads"].map((s) => `${s}.spec.ts`);
  const done = runId === RUN.shard4;
  return [
    `Running 42 tests using 8 workers, shard ${shard} of 4`,
    "",
    ...specs.flatMap((spec, i) => Array.from({ length: done ? 7 : 4 }, (_, k) => `  ${green("✓")}  ${(i * 7 + k + 1).toString().padStart(2)} [chromium] › ${spec}:${12 + k * 9}:5 › case ${k + 1} (${(1.2 + ((i + k) % 5) * 0.7).toFixed(1)}s)`)),
    ...(done ? ["", `  ${green("42 passed")} (2.5m)`] : []),
    "",
  ].join("\n");
}

function benchLiveBacklog(): string {
  return [
    `   ${green("Compiling")} kestrel-ingest v0.9.0 (/home/halterio/kestrel/crates/ingest)`,
    `    ${green("Finished")} \`bench\` profile [optimized] target(s) in 38.02s`,
    `     ${green("Running")} benches/ingest.rs (target/release/deps/ingest-1f0c2d)`,
    "Benchmarking ingest/batch_1k: Warming up for 3.0000 s",
    "Benchmarking ingest/batch_1k: Collecting 100 samples in estimated 112.4 s (5050 iterations)",
    "Benchmarking ingest/batch_1k: Analyzing",
    `ingest/batch_1k  time:   [${bold("1.06 s")} 1.08 s 1.11 s]`,
    `                 change: [${green("-80.1%")} -79.9% -79.6%] (p = 0.00 < 0.05)`,
    `                 ${green("Performance has improved.")}`,
    "Benchmarking ingest/batch_10k: Warming up for 3.0000 s",
    "",
  ].join("\n");
}

/** The lines the live run adds while the demo plays. */
export const BENCH_LIVE_MORE = [
  "Benchmarking ingest/batch_10k: Collecting 100 samples in estimated 218.9 s (200 iterations)",
  "Benchmarking ingest/batch_10k: Analyzing",
  `ingest/batch_10k time:   [${bold("10.4 s")} 10.6 s 10.8 s]`,
  `                 change: [${green("-80.4%")} -80.2% -79.9%] (p = 0.00 < 0.05)`,
  "Benchmarking ingest/batch_100k: Warming up for 3.0000 s",
  "Benchmarking ingest/batch_100k: Collecting 10 samples in estimated 1061 s (10 iterations)",
];

let verbose: string | undefined;
/** About 5 MB of a verbose build: the surface must stay fast with it. */
function verboseLog(): string {
  if (verbose !== undefined) return verbose;
  const lines: string[] = [];
  for (let i = 0; lines.length < 42_000; i++) {
    const krate = `crate-${String(i % 480).padStart(3, "0")}`;
    lines.push(`   ${green("Compiling")} ${krate} v0.${i % 17}.${i % 5}`);
    lines.push(`     ${green("Running")} \`/home/halterio/.rustup/toolchains/stable/bin/rustc --crate-name ${krate.replace("-", "_")} --edition=2021 src/lib.rs --error-format=json --json=diagnostic-rendered-ansi --crate-type lib --emit=dep-info,metadata,link -C opt-level=0 -C embed-bitcode=no -C debuginfo=2 --cfg 'feature="default"' -C metadata=${(i * 2654435761).toString(16).slice(0, 16)} --out-dir /home/halterio/kestrel/target/debug/deps\``);
  }
  lines.push(`    ${green("Finished")} \`dev\` profile [unoptimized + debuginfo] target(s) in 6m 02s`, "");
  verbose = lines.join("\n");
  return verbose;
}

const encoder = new TextEncoder();
export const bytesOf = (s: string): number => encoder.encode(s).length;

// ───────────────────────────── runs ─────────────────────────────

const summary = (run: SandboxRun): SandboxRunSummary => ({
  id: run.id,
  command: run.command,
  background: run.background,
  startedAt: run.startedAt,
  timedOut: run.timedOut,
  stopped: run.stopped,
  changedFiles: run.changedFiles.length,
  ...(run.endedAt !== undefined ? { endedAt: run.endedAt } : {}),
  ...(run.exitCode !== undefined ? { exitCode: run.exitCode } : {}),
  ...(run.durationMs !== undefined ? { durationMs: run.durationMs } : {}),
  ...(run.patch !== undefined ? { patch: run.patch } : {}),
  ...(run.cores !== undefined ? { cores: run.cores } : {}),
  ...(run.heldReason !== undefined ? { heldReason: run.heldReason } : {}),
  heldForSafety: run.heldForSafety,
});

export { summary as runSummary };

const TAIL = 16 * 1024;
function run(over: Omit<SandboxRun, "outputBytes" | "tail" | "cwd" | "background" | "timedOut" | "stopped" | "changedFiles" | "heldForSafety" | "executables" | "stoppedLeftovers"> & Partial<SandboxRun>): SandboxRun {
  const output = runOutput(over.id);
  return {
    cwd: "",
    background: false,
    timedOut: false,
    stopped: false,
    changedFiles: [],
    heldForSafety: false,
    executables: [],
    stoppedLeftovers: false,
    ...over,
    outputBytes: bytesOf(output),
    tail: output.length > TAIL ? output.slice(output.length - TAIL) : output,
  };
}

const file = (path: string, change: string, binary = false) => ({ path, change, binary });

/** The host's words (crates/engine/src/cloud_sandbox/mod.rs, git.rs). */
export const HOST_NOTES = {
  folderChanged: "The folder changed while it ran.",
  readOnly: "This session is Read only, so the run’s changes stayed in the sandbox; nothing in the folder changed.",
  safety: "Held for safety: it makes or changes a symbolic link (benches/fixtures/latest), which could lead outside the folder. Nothing was applied.",
  deletedHere: "The sandbox was deleted. The next run makes a new one.",
  deletedElsewhere: "The sandbox was deleted (on another device, or by Halterio Cloud after a long stop). The next run makes a new one.",
} as const;

/** The benchmark session's runs, newest first. The live one started 160 s ago. */
export function benchRuns(t0: number): SandboxRun[] {
  return [
    run({ id: RUN.benchLive, command: BENCH_COMMANDS.live, startedAt: t0 - 160_000, cores: 8 }),
    run({ id: RUN.verbose, command: BENCH_COMMANDS.verbose, startedAt: t0 - 7 * MIN, endedAt: t0 - 7 * MIN + 362_000, exitCode: 0, durationMs: 362_000, patch: "none", cores: 8 }),
    run({ id: RUN.fixtures, command: BENCH_COMMANDS.fixtures, startedAt: t0 - 8 * MIN + 1_000, endedAt: t0 - 8 * MIN + 7_200, exitCode: 0, durationMs: 6_200, patch: "held", heldReason: HOST_NOTES.folderChanged, cores: 8, changedFiles: [file("benches/fixtures/batch_1k.bin", "added", true), file("benches/fixtures/batch_10k.bin", "added", true), file("benches/fixtures/README.md", "modified")] }),
    run({ id: RUN.release, command: BENCH_COMMANDS.release, startedAt: t0 - 13 * MIN + 40_000, endedAt: t0 - 13 * MIN + 280_000, timedOut: true, durationMs: 240_000, patch: "none", cores: 8 }),
    run({ id: RUN.devServer, command: BENCH_COMMANDS.devServer, background: true, startedAt: t0 - 13 * MIN + 20_000, endedAt: t0 - 12 * MIN + 30_000, stopped: true, durationMs: 70_000, patch: "skipped", cores: 4 }),
    run({ id: RUN.testIngest, command: BENCH_COMMANDS.testIngest, startedAt: t0 - 13 * MIN + 10_000, endedAt: t0 - 13 * MIN + 26_000, exitCode: 101, durationMs: 16_000, patch: "none", cores: 4 }),
    run({ id: RUN.benchProfile, command: BENCH_COMMANDS.profile, startedAt: t0 - 13 * MIN + 1_000, endedAt: t0 - 13 * MIN + 9_000, exitCode: 0, durationMs: 98_000, patch: "applied", cores: 4, changedFiles: [file("benches/ingest.rs", "modified"), file("benches/baseline.json", "modified"), file("scripts/profile.sh", "added")], executables: ["scripts/profile.sh"] }),
  ];
}

// ───────────────────────────── records ─────────────────────────────

export interface DemoSandboxWorld {
  records: SessionSandbox[];
  /** Runs behind the records, by sandbox (`slotKey`). */
  runs: Map<string, SandboxRun[]>;
  /** The edge's sandboxes whose session isn't in this app's list. */
  orphans: AccountSandbox[];
  /** Extra rows for `busy`. */
  devices: Device[];
  spaces: Space[];
  chats: Chat[];
  sessions: Session[];
  computers: CloudComputer[];
  /** Sessions whose row should read idle (`none`). */
  idle: string[];
}

const PORT_URL = "https://sb-5b0f3a2c-3000.on.boat.dev";

function record(sessionId: string, hostDeviceId: string, over: Partial<SessionSandbox>, runs: readonly SandboxRun[] = []): SessionSandbox {
  const summaries = runs.slice(0, 10).map(summary);
  const live = summaries.find((r) => r.endedAt === undefined && !r.background) ?? summaries.find((r) => r.endedAt === undefined);
  return {
    sessionId,
    hostDeviceId,
    state: "idle",
    rawState: over.state ?? "idle",
    machine: "default",
    cores: 4,
    memoryGb: 8,
    runs: summaries,
    liveRuns: summaries.filter((r) => r.background && r.endedAt === undefined).length,
    ports: [],
    seconds: 0,
    updatedAt: 0,
    ...(live !== undefined ? { run: live } : summaries[0] !== undefined ? { run: summaries[0] } : {}),
    ...over,
    // As the host writes it: no ports unless it is awake.
    ...(portsShown(over.state ?? "idle") ? {} : { ports: [] }),
  };
}

const uuidish = (n: number) => `sb-${n.toString(16).padStart(8, "0")}-4c1d-4e7a-9b2f-${(n * 7919).toString(16).padStart(12, "0")}`;

/** The benchmark session's sandbox in a chosen state. */
function benchRecord(t0: number, state: DemoSandboxState | undefined, runs: SandboxRun[]): { record: SessionSandbox | undefined; runs: SandboxRun[] } {
  const held = { runId: RUN.fixtures, files: runs.find((r) => r.id === RUN.fixtures)?.changedFiles ?? [], at: t0 - 8 * MIN + 7_200 };
  const base = record(S.bench, CLOUD, { sandboxId: uuidish(1), machine: "large", cores: 8, memoryGb: 16, state: "running", rawState: "running", ports: [{ port: 3000, url: PORT_URL }], seconds: 5_400, heldPatch: held, updatedAt: t0 - 160_000 }, runs);
  const ended = runs.filter((r) => r.id !== RUN.benchLive);
  const kept = { sandboxId: base.sandboxId, machine: base.machine, cores: base.cores, memoryGb: base.memoryGb, ports: base.ports, seconds: base.seconds, updatedAt: base.updatedAt };
  const quiet = (s: SessionSandbox["state"], over: Partial<SessionSandbox> = {}) => ({ record: record(S.bench, CLOUD, { ...kept, state: s, rawState: s, ...over }, ended), runs: ended });
  switch (state) {
    case undefined:
    case "running":
    case "held":
      return { record: base, runs };
    case "heldSafety": {
      // The same run, held for safety: Apply refuses it, only Drop is offered.
      const safe = runs.map((r) => (r.id === RUN.fixtures ? { ...r, heldReason: HOST_NOTES.safety, heldForSafety: true, changedFiles: [...r.changedFiles, file("benches/fixtures/latest", "added")] } : r));
      const files = safe.find((r) => r.id === RUN.fixtures)?.changedFiles ?? [];
      return { record: record(S.bench, CLOUD, { ...kept, state: "running", rawState: "running", heldPatch: { ...held, files } }, safe), runs: safe };
    }
    case "background": {
      const bg = [
        run({ id: "r-b9000001", command: "npm run dev -- --port 3000", background: true, startedAt: t0 - 6 * MIN, cores: 8 }),
        run({ id: "r-b9000002", command: "redis-server --port 6380", background: true, startedAt: t0 - 6 * MIN - 5_000, cores: 8 }),
      ];
      const all = [runs[0] as SandboxRun, ...bg, ...ended];
      return { record: record(S.bench, CLOUD, { ...kept, state: "running", rawState: "running" }, all), runs: all };
    }
    case "creating":
      return { record: record(S.bench, CLOUD, { state: "creating", rawState: "creating", machine: "large", cores: 8, memoryGb: 16, message: "Asking for a sandbox (8 cores, 16 GB)", updatedAt: t0 - 20_000 }), runs: [] };
    case "starting":
      return quiet("starting", { message: "Waking the sandbox", ports: [] });
    case "syncing":
      return quiet("syncing", { message: "Sending the session’s files (38 MB)" });
    case "idle":
      return quiet("idle");
    case "stopped":
      return quiet("stopped");
    case "error":
      return quiet("error", { message: "Boat had no machine of that size free. The next run tries again." });
    case "deleted": {
      // As a host leaves it (§10.3): the old id, the message, no ports or held changes; the
      // runs stay (the one going was stopped with it), their output went with the sandbox.
      const live = runs[0] as SandboxRun;
      const left = [{ ...live, endedAt: t0 - 20_000, durationMs: 140_000, stopped: true, patch: "none" as const }, ...ended];
      return { record: record(S.bench, CLOUD, { ...kept, state: "deleted", rawState: "deleted", message: HOST_NOTES.deletedElsewhere, ports: [], updatedAt: t0 - 20_000 }, left), runs: left };
    }
  }
}

export function demoSandboxWorld(t0: number, seed: DemoSandboxSeed, state?: DemoSandboxState): DemoSandboxWorld {
  const world: DemoSandboxWorld = { records: [], runs: new Map(), orphans: [], devices: [], spaces: [], chats: [], sessions: [], computers: [], idle: [] };
  if (seed === "none") {
    world.idle = [S.bench];
    return world;
  }
  const bench = benchRecord(t0, state, benchRuns(t0));
  if (bench.record) world.records.push(bench.record);
  world.runs.set(S.bench, bench.runs);

  const relayRuns = [run({ id: RUN.relayTest, command: "cargo test -p kestrel-relay --test reconnect", startedAt: t0 - 6 * MIN, endedAt: t0 - 6 * MIN + 41_000, exitCode: 0, durationMs: 41_000, patch: "applied", cores: 4, stoppedLeftovers: true, changedFiles: [file("tests/common/mod.rs", "modified"), file("tests/reconnect.rs", "modified")] })];
  world.records.push(record(S.relay, MAC, { sandboxId: uuidish(2), state: "idle", rawState: "idle", seconds: 1_310, updatedAt: t0 - 5 * MIN }, relayRuns));
  world.runs.set(S.relay, relayRuns);

  // A Read only session: its run's changes stayed in the sandbox.
  const auditRuns = [run({ id: RUN.auditBuild, command: "cargo build --release", startedAt: t0 - 70 * MIN, endedAt: t0 - 68 * MIN, exitCode: 0, durationMs: 134_000, patch: "skipped", heldReason: HOST_NOTES.readOnly, cores: 4, changedFiles: [file("Cargo.lock", "modified")] })];
  world.records.push(record(S.audit, MAC, { sandboxId: uuidish(3), state: "stopped", rawState: "stopped", seconds: 7_380, updatedAt: t0 - 40 * MIN }, auditRuns));
  world.runs.set(S.audit, auditRuns);

  world.orphans.push(orphan(t0, 9, { sessionTitle: "Profile the parser", hostName: "Studio", state: "ready", seconds: 2_700, run: { id: "r-o1", command: "cargo flamegraph --bench parse", startedAt: t0 - 4 * MIN } }));

  if (seed === "busy") busy(t0, world);
  return world;
}

function orphan(t0: number, n: number, over: Partial<AccountSandbox>): AccountSandbox {
  return {
    id: uuidish(n),
    sessionId: `gone-${n}`,
    hostDeviceId: `mac-studio-${n}`,
    state: "ready",
    machine: "default",
    size: { id: "default", vcpu: 4, memoryGb: 8 },
    clamped: false,
    createdAt: t0 - 2 * HOUR,
    provider: "boat",
    seconds: 0,
    ports: [],
    ...over,
  };
}

/**
 * The account's one Cloud computer and a Linux workstation, twelve agents, thirteen
 * sandbox rows. The header's count is the edge's (`accountList`: provisioning, starting and
 * ready ones), worked out from these rows: 8, the one being created counted.
 */
function busy(t0: number, world: DemoSandboxWorld): void {
  world.devices.push({ id: WORKSTATION, name: "Mara’s workstation", platform: "linux", version: "0.5.0", createdAt: t0 - 30 * 24 * HOUR, lastSeenAt: t0, capabilities: ["message-queue-v1", "remote-link-v1"] });
  world.spaces.push({ id: SP_HERON_WS, deviceId: WORKSTATION, path: "/home/mara/src/heron-api", gitDetected: true, repositoryId: "github.com/fennel-labs-halterio-demo/heron-api", githubRepo: "fennel-labs-halterio-demo/heron-api", createdAt: t0 - 20 * 24 * HOUR });

  const SONNET = cfg("claude-code", "claude-sonnet-4-5", "medium", { contextWindow: "200k" });
  let n = 20;
  const add = (opts: { title: string; device: string; space: string; status: Session["status"]; ago: number; config?: Chat["config"]; sandbox?: Partial<SessionSandbox>; runs?: SandboxRun[]; others?: { name: string; sandbox: Partial<SessionSandbox>; runs?: SandboxRun[] }[] }) => {
    const id = `b5${(n++).toString(16).padStart(6, "0")}-busy`;
    world.chats.push({ id, archived: false, deviceId: opts.device, spaceId: opts.space, title: opts.title, config: opts.config ?? CLAUDE, cwd: opts.device === CLOUD ? "/home/halterio/kestrel" : "/home/mara/src/heron-api", createdAt: t0 - opts.ago - 10 * MIN, lastMessageAt: t0 - opts.ago, roomGen: 2 });
    world.sessions.push({ chatId: id, deviceId: opts.device, status: opts.status, updatedAt: t0, runningSubagents: 0, ...(opts.status !== "idle" ? { startedAt: t0 - opts.ago } : { lastTurnOutcome: { status: "completed", finishedAt: t0 - opts.ago } }) });
    if (opts.sandbox) {
      const runs = opts.runs ?? [];
      const first = record(id, opts.device, { sandboxId: opts.sandbox.state === "error" ? undefined : uuidish(n), ...opts.sandbox, rawState: opts.sandbox.state ?? "idle", updatedAt: t0 - opts.ago }, runs);
      world.runs.set(id, runs);
      const others = (opts.others ?? []).map((o, i) => {
        world.runs.set(slotKey(id, o.name), o.runs ?? []);
        return record(id, opts.device, { sandboxId: uuidish(n * 100 + i), ...o.sandbox, name: o.name, rawState: o.sandbox.state ?? "idle", updatedAt: t0 - opts.ago }, o.runs ?? []);
      });
      world.records.push(others.length > 0 ? { ...first, others } : first);
    }
    return id;
  };
  const live = (id: string, command: string, ago: number, background = false, cores = 4) => run({ id, command, startedAt: t0 - ago, background, cores });
  const ended = (id: string, command: string, ago: number, ms: number, exitCode: number, cores = 8) => run({ id, command, startedAt: t0 - ago, endedAt: t0 - ago + ms, durationMs: ms, exitCode, patch: "none", cores });

  // The Cloud computer: the benchmark (seeded above) and four more. The end-to-end suite runs
  // in three sandboxes at once: the session's first and two it added by name.
  const shards = add({
    title: "Shard the end-to-end suite",
    device: CLOUD,
    space: SP_KESTREL_CLOUD,
    status: "working",
    ago: 6 * MIN,
    sandbox: { state: "running", machine: "large", cores: 8, memoryGb: 16, seconds: 3_100 },
    runs: [live(RUN.shardFirst, SHARD_COMMANDS.first, 4 * MIN, false, 8), live("r-e2e00002", "pnpm preview --port 4173", 9 * MIN, true, 8), live("r-e2e00003", "docker compose up postgres", 9 * MIN, true, 8)],
    others: [
      { name: "shard-3", sandbox: { state: "running", machine: "large", cores: 8, memoryGb: 16, seconds: 1_450 }, runs: [live(RUN.shard3, SHARD_COMMANDS.shard3, 4 * MIN, false, 8)] },
      // Done first, and stopped by the edge once it sat idle.
      { name: "shard-4", sandbox: { state: "stopped", machine: "large", cores: 8, memoryGb: 16, seconds: 610 }, runs: [ended(RUN.shard4, SHARD_COMMANDS.shard4, 4 * MIN, 151_000, 0)] },
    ],
  });
  if (shards !== BUSY_SHARDS) throw new Error(`the sharded session's id moved: ${shards}`);
  add({ title: "Bump Rust to 1.92", device: CLOUD, space: SP_KESTREL_CLOUD, status: "awaitingInput", ago: 3 * MIN, config: CODEX, sandbox: { state: "stopped", seconds: 900 } });
  add({ title: "Fix the Windows path test", device: CLOUD, space: SP_KESTREL_CLOUD, status: "working", ago: 2 * MIN, config: SONNET });
  add({ title: "Profile memory in the indexer", device: CLOUD, space: SP_KESTREL_CLOUD, status: "idle", ago: 50 * MIN, sandbox: { state: "stopped", seconds: 10_800 } });

  // Mara's workstation: seven, four of them with a sandbox (the page lists those).
  add({ title: "Port the importer to Arrow", device: WORKSTATION, space: SP_HERON_WS, status: "working", ago: 5 * MIN, sandbox: { state: "syncing", message: "Sending the session’s files (112 MB)", machine: "large", cores: 8, memoryGb: 16, seconds: 240 } });
  add({ title: "Load test the ingest API", device: WORKSTATION, space: SP_HERON_WS, status: "working", ago: 1 * MIN, config: SONNET, sandbox: { state: "creating", message: "Asking for a sandbox (16 cores, 32 GB)", machine: "xlarge", cores: 16, memoryGb: 32 } });
  add({ title: "Nightly fuzzing of the parser", device: WORKSTATION, space: SP_HERON_WS, status: "working", ago: 48 * MIN, sandbox: { state: "running", seconds: 9_000 }, runs: [live("r-fuzz0001", "cargo +nightly fuzz run parse_request -- -max_total_time=3600", 47 * MIN, true)] });
  add({ title: "Upgrade the Postgres driver", device: WORKSTATION, space: SP_HERON_WS, status: "awaitingInput", ago: 11 * MIN, config: CODEX });
  add({ title: "Flaky snapshot tests", device: WORKSTATION, space: SP_HERON_WS, status: "idle", ago: 25 * MIN, sandbox: { state: "error", message: "Boat refused the start: too many starts this minute; try again later." } });
  add({ title: "Translate the onboarding copy", device: WORKSTATION, space: SP_HERON_WS, status: "working", ago: 7 * MIN, config: SONNET });
  add({ title: "Regenerate the API client", device: WORKSTATION, space: SP_HERON_WS, status: "working", ago: 90_000, config: CODEX });
}

/** The edge's word for a record's state. */
export function edgeStateOf(state: SessionSandbox["state"]): string {
  switch (state) {
    case "creating":
      return "provisioning";
    case "starting":
      return "starting";
    case "stopping":
      return "stopping";
    case "stopped":
      return "stopped";
    case "error":
      return "error";
    default:
      return "ready";
  }
}

/** The edge's row for a record, as `GET /cloud/{org}/sandboxes` lists it. */
export function edgeView(rec: SessionSandbox, title: string | undefined, hostName: string | undefined, t0: number): AccountSandbox | undefined {
  // A record still asking for its first sandbox, or one that was deleted: the edge has none.
  if (rec.sandboxId === undefined || rec.state === "deleted") return undefined;
  const machine = rec.machine ?? "default";
  const view: AccountSandbox = {
    id: rec.sandboxId,
    sessionId: rec.sessionId,
    hostDeviceId: rec.hostDeviceId,
    state: edgeStateOf(rec.state),
    machine,
    size: { id: machine, vcpu: rec.cores ?? 4, memoryGb: rec.memoryGb ?? 8 },
    clamped: false,
    createdAt: t0 - HOUR,
    provider: "boat",
    seconds: rec.seconds,
    ports: rec.ports,
    ...(title !== undefined ? { sessionTitle: title } : {}),
    ...(rec.name !== undefined ? { name: rec.name } : {}),
    ...(hostName !== undefined ? { hostName } : {}),
  };
  if (rec.run) view.run = { id: rec.run.id, command: rec.run.command, startedAt: rec.run.startedAt, ...(rec.run.endedAt !== undefined ? { endedAt: rec.run.endedAt } : {}), ...(rec.run.exitCode !== undefined ? { exitCode: rec.run.exitCode } : {}) };
  return view;
}
