// Demo transcripts. Together they exercise every MessagePart kind and every ToolCall kind.

import type {
  MessagePart,
  SessionMessageEntry,
  TodoItem,
  ToolCall,
  ToolPart,
  UserInputQuestion,
} from "../../model/types";
import { BOX, CLOUD, HOUR, MAC, MIN, S, AUDIT_PR, SP_KESTREL } from "./data";
import { isKickoff, kickoffPrompt } from "../../model/hive";
import { BENCH_COMMANDS, BUSY_SHARDS, SHARD_COMMANDS } from "./fixtures/sandboxes";

let seq = 0;
const id = (prefix: string) => `${prefix}-${(++seq).toString(36)}`;

export const text = (t: string): MessagePart => ({ kind: "text", id: id("t"), text: t });
export const reasoning = (t: string): MessagePart => ({ kind: "reasoning", id: id("r"), text: t });
export const tool = (call: ToolCall, over: Partial<ToolPart> = {}): ToolPart => ({
  kind: "tool",
  id: id("toolu"),
  call,
  isError: false,
  resolved: true,
  ...over,
});
export const exec = (command: string, output?: string, over: Partial<ToolPart> = {}) => tool({ kind: "exec", command }, { output, ...over });
export const read = (path: string) => tool({ kind: "readFile", path });
export const edit = (path: string, additions: number, deletions: number, over: Partial<ToolPart> = {}) =>
  tool({ kind: "editFile", path }, { diffStats: [{ path, additions, deletions }], ...over });
export const write = (path: string, additions: number) => tool({ kind: "writeFile", path }, { diffStats: [{ path, additions, deletions: 0 }] });
export const todo = (items: TodoItem[]) => tool({ kind: "todo", items });
/** A call to one of the `halterio` MCP server's tools, as the synced transcript keeps it. */
export const halterio = (name: string, input: Record<string, unknown>, isError = false, resolved = true) => tool({ kind: "mcp", server: "halterio", tool: name, input }, { isError, resolved });
/** `sandbox_run`: its kept input (`command`, `background`, `needs`), never its output. */
export const sandboxRun = (command: string, needs?: { cores?: number; gpu?: boolean; background?: boolean; sandbox?: string }, isError = false, resolved = true) => {
  const { background, sandbox, ...rest } = needs ?? {};
  const input: Record<string, unknown> = { command };
  if (sandbox !== undefined) input.sandbox = sandbox;
  if (background) input.background = true;
  if (Object.keys(rest).length > 0) input.needs = rest;
  return halterio("sandbox_run", input, isError, resolved);
};

export const user = (at: number, body: string, deviceId = MAC): SessionMessageEntry => ({
  id: id("msg"),
  role: "user",
  parts: [{ kind: "text", id: "t0", text: body }],
  createdAt: at,
  deviceId,
});

export const assistant = (
  at: number,
  parts: MessagePart[],
  over: Partial<SessionMessageEntry> = {},
): SessionMessageEntry => ({
  id: id("msg"),
  role: "assistant",
  parts,
  createdAt: at,
  deviceId: MAC,
  status: "complete",
  ...over,
});

const RATE_LIMIT_QUESTIONS: UserInputQuestion[] = [
  {
    id: "q1",
    header: "Limiter",
    question: "Which rate-limiting strategy should the ingest endpoint use?",
    options: ["Token bucket per API key", "Sliding window per API key", "Fixed window per IP"],
    multiSelect: false,
    multiline: false,
    optionDetails: [
      { description: "Allows short bursts, refills steadily. Matches how the SDKs batch.", preview: "capacity = 120\nrefill   = 2 tokens/s\nkey      = api_key_id" },
      { description: "Strict: never more than N requests in any 60 s span. Costs one sorted set per key." },
      { description: "Simplest, but shared NATs get throttled together and keys are not isolated." },
    ],
  },
  {
    id: "q2",
    header: "Storage",
    question: "Where should the counters live?",
    options: ["In memory (per instance)", "Redis", "Postgres advisory rows"],
    multiSelect: false,
    multiline: false,
    optionDetails: [
      { description: "No new dependency. Limits are per instance, so three instances allow 3× the rate." },
      { description: "Shared across instances. Adds a Redis round trip to every ingest call." },
      { description: "Shared and durable, but the slowest of the three." },
    ],
  },
  {
    id: "q3",
    header: "Responses",
    question: "What should a throttled request get back?",
    options: ["429 with Retry-After", "429 with Retry-After and X-RateLimit headers", "503"],
    multiSelect: true,
    multiline: false,
  },
];

/** The reply the demo streams into the working session, in chunks. */
export const RELAY_STREAM =
  "The reconnect test races on a shared port. `spawn_relay()` binds `127.0.0.1:0`, reads the port, drops the listener, and hands the number to the server task — so between the drop and the server’s own `bind`, a parallel test can take the same port.\n\n" +
  "I’m changing the helper to keep the listener alive and pass it to the server, which removes the window entirely:\n\n" +
  "```rust\nlet listener = TcpListener::bind(\"127.0.0.1:0\").await?;\nlet addr = listener.local_addr()?;\ntokio::spawn(relay::serve(listener, state.clone()));\n```\n\n" +
  "Two tests also slept for a fixed 200 ms before reconnecting. I replaced those sleeps with a wait on the relay’s `ready` notification, so the test no longer depends on timing.";

export const RELAY_STREAM_SHOWN = 258;

export interface DemoTranscripts {
  entries: Record<string, SessionMessageEntry[]>;
  /** The streaming entry and text part of the working session. */
  relayLive: { entryId: string; partId: string };
  contextTokens: Record<string, number>;
}

export function demoTranscripts(t0: number): DemoTranscripts {
  seq = 0;
  const entries: Record<string, SessionMessageEntry[]> = {};

  // ── working: streaming text and a live tool group ──
  const relayText = text(RELAY_STREAM.slice(0, RELAY_STREAM_SHOWN));
  const relayLive = assistant(
    t0 - 95_000,
    [
      reasoning("The failure is `AddrInUse` on reconnect, and only when the suite runs in parallel. That points at the port helper rather than the relay itself."),
      todo([
        { text: "Reproduce the flake under --test-threads=8", done: true, status: "completed" },
        { text: "Find where the port is chosen", done: true, status: "completed" },
        { text: "Keep the listener alive across the handoff", done: false, status: "inProgress" },
        { text: "Replace fixed sleeps with a ready signal", done: false, status: "pending" },
        { text: "Run the suite 10 times", done: false, status: "pending" },
      ]),
      exec("cargo test -p kestrel --test relay_reconnect -- --test-threads=8", "test reconnects_after_host_restart ... FAILED", { isError: true }),
      tool({ kind: "search", pattern: "TcpListener::bind", path: "tests" }, { output: "tests/common/mod.rs:41: let listener = TcpListener::bind(\"127.0.0.1:0\")…" }),
      read("tests/common/mod.rs"),
      read("src/relay/socket.rs"),
      tool({ kind: "unknown", name: "Agent: Map every test that uses spawn_relay" }, { subagentRef: "sub-relay-map", subagentStatus: "running", subagentTail: "Reading tests/relay_reconnect.rs…" }),
      relayText,
      edit("tests/common/mod.rs", 9, 6),
      edit("tests/relay_reconnect.rs", 4, 4),
      exec("cargo test -p kestrel --test relay_reconnect -- --test-threads=8", undefined, { resolved: false }),
    ],
    { status: "streaming" },
  );
  // The text part streams last on screen: keep it as the final part so appends read naturally.
  relayLive.parts = [...relayLive.parts.filter((p) => p !== relayText), relayText];
  entries[S.relay] = [
    user(t0 - 26 * MIN, "The relay reconnect test fails about one run in five on CI. Find out why and fix it."),
    assistant(
      t0 - 25 * MIN,
      [
        reasoning("Start by reading the test and its helpers before running anything."),
        tool({ kind: "glob", pattern: "tests/**/relay*.rs" }, { output: "tests/relay_reconnect.rs" }),
        read("tests/relay_reconnect.rs"),
        exec("cargo test -p kestrel --test relay_reconnect", "test result: ok. 6 passed; 0 failed"),
        text("It passes when run alone, so the flake needs the rest of the suite running beside it. I’ll run it with eight threads until it fails, then look at what the tests share."),
      ],
      { durationMs: 48_000 },
    ),
    user(t0 - 2 * MIN, "Go ahead. Keep the fix inside the test helpers if you can."),
    relayLive,
  ];

  entries[S.relaySideA] = [
    user(t0 - 9 * MIN, "Why would two tests get the same port if each binds to port 0?"),
    assistant(t0 - 8 * MIN, [
      text("Binding to port 0 is safe only while the listener stays open. The helper in [tests/common/mod.rs](tests/common/mod.rs#L12) closes it and re-binds by number, and the OS is free to hand that number to someone else in between."),
      {
        kind: "input",
        id: "req-side-1",
        requestId: "req-side-1",
        resolved: false,
        questions: [{ id: "q1", header: "Approve", question: "Run `lsof -i :54021` to see who holds the port right now?", options: ["Allow", "Deny"], multiSelect: false, multiline: false }],
      },
    ], { status: "streaming" }),
  ];
  entries[S.relaySideB] = [
    user(t0 - 18 * MIN, "Did tungstenite change its close handshake in the last two releases?"),
    assistant(t0 - 15 * MIN, [
      tool({ kind: "webSearch", query: "tungstenite changelog close handshake 0.24" }, { output: "3 results" }),
      tool({ kind: "webFetch", url: "https://docs.rs/crate/tungstenite/latest/source/CHANGELOG.md" }, { output: "CHANGELOG.md · 41 KB" }),
      text("No. The close handshake has not changed since 0.20; 0.24 only tightened the default frame size limits. The flake is not coming from the library."),
    ], { durationMs: 21_000 }),
  ];

  // ── needs you: a paged, multi-option question ──
  entries[S.rateLimit] = [
    user(t0 - 52 * MIN, "Add rate limiting to POST /v1/ingest. We have had two customers hammer it this week."),
    assistant(t0 - 51 * MIN, [
      reasoning("Check how requests are authenticated first: the limiter key depends on it."),
      read("src/routes/ingest.rs"),
      tool({ kind: "search", pattern: "api_key_id" }, { output: "14 matches in 5 files" }),
      tool({ kind: "mcp", server: "linear", tool: "get_issue", input: { id: "KES-482" } }, { output: "KES-482 · Ingest: add per-key limits" }),
      text("Every ingest call carries an API key, and the issue asks for per-key limits. There are three reasonable designs and they differ in how bursts are treated and in what they need at runtime, so I’d like you to choose before I write anything."),
      { kind: "input", id: "req-rate-1", requestId: "req-rate-1", resolved: false, questions: RATE_LIMIT_QUESTIONS },
    ], { status: "streaming", deviceId: MAC }),
  ];

  // ── failed ──
  entries[S.figment] = [
    user(t0 - 3 * HOUR, "Replace our hand-rolled config loader with figment. Keep the env var names."),
    assistant(t0 - 170 * MIN, [
      read("src/config.rs"),
      tool({ kind: "applyPatch", path: "src/config.rs" }, { diffStats: [{ path: "src/config.rs", additions: 61, deletions: 148 }] }),
      edit("Cargo.toml", 1, 0),
      exec("cargo check", "error[E0277]: the trait bound `Duration: Deserialize<'_>` is not satisfied", { isError: true }),
      text("The loader is ported, but `Duration` fields no longer deserialize: the old loader parsed `30s` by hand. I’ll add `humantime-serde` for those fields."),
      edit("src/config.rs", 6, 2),
      exec("cargo check", "Finished `dev` profile in 4.2s"),
    ], { durationMs: 212_000 }),
    user(t0 - 43 * MIN, "Now run the full test suite."),
    assistant(t0 - 42 * MIN, [
      exec("cargo test", "running 212 tests…", { resolved: true }),
      { kind: "error", id: id("err"), message: "Cursor stopped responding: the agent process exited with status 1 (out of memory while linking tests)." },
    ], { status: "aborted" }),
  ];

  // ── done, with a result card and a pull request ──
  entries[S.audit] = [
    user(t0 - 2 * HOUR, "GET /v1/audit returns everything in one response and is timing out for big tenants. Add cursor pagination."),
    assistant(t0 - 118 * MIN, [
      reasoning("The list is ordered by created_at descending. A cursor over (created_at, id) keeps pages stable while new events arrive, where an offset would skip or repeat rows."),
      read("src/routes/audit.rs"),
      read("src/audit.rs"),
      tool({ kind: "search", pattern: "fn list\\(", path: "src" }, { output: "src/audit.rs:88: pub async fn list(&self, actor: Option<&str>, limit: usize)" }),
      todo([
        { text: "Add a pagination module with an opaque cursor", done: true, status: "completed" },
        { text: "Thread the cursor through AuditStore::list", done: true, status: "completed" },
        { text: "Return {items, next_cursor} from the handler", done: true, status: "completed" },
        { text: "Tests: paging, garbled cursor", done: true, status: "completed" },
        { text: "Update the docs", done: true, status: "completed" },
      ]),
      write("src/pagination.rs", 43),
      edit("src/routes/audit.rs", 27, 6),
      edit("src/audit.rs", 14, 5),
      edit("tests/audit_api.rs", 39, 3),
      exec("cargo test -p kestrel --test audit_api", "test result: ok. 4 passed; 0 failed"),
      write("docs/audit-log.md", 9),
      exec("git rm docs/audit.md", "rm 'docs/audit.md'"),
      text(
        "Pagination is in. `GET /v1/audit` now answers with one page:\n\n" +
          "```json\n{ \"items\": [ … ], \"next_cursor\": \"eyJjcmVhdGVkX2F0Ijo…\" }\n```\n\n" +
          "### What changed\n\n" +
          "- **`src/pagination.rs`** — an opaque `Cursor` over `(created_at, id)`, a `Page<T>` envelope and `page_size`, which clamps `limit` to 1–200 (default 50).\n" +
          "- **`src/routes/audit.rs`** — the handler fetches `limit + 1` rows to learn whether another page exists, then trims.\n" +
          "- **`tests/audit_api.rs`** — walks five events in pages of two and checks each appears exactly once; a garbled cursor is a `400`.\n\n" +
          "> This changes the response shape from an array to an object. The two SDKs read `items` already behind a flag, so they need only the flag flipped.\n\n" +
          "| Page size | p50 | p99 |\n| --- | --- | --- |\n| 50 | 4 ms | 11 ms |\n| 200 | 9 ms | 23 ms |\n",
      ),
      exec("gh pr create --fill --base main", AUDIT_PR.url),
      {
        kind: "result",
        id: id("res"),
        status: "done",
        summary: "Cursor pagination for the audit log, with tests and docs. Pull request #212 is open.",
        artifacts: { branch: "halterio/brisk-heron", files: ["src/pagination.rs", "src/routes/audit.rs", "tests/audit_api.rs", "docs/audit-log.md"], prUrl: AUDIT_PR.url, notes: "The response shape changed from an array to {items, next_cursor}." },
      },
    ], { durationMs: 371_000 }),
  ];

  entries[S.backoff] = [
    user(t0 - 5 * HOUR, "Explain how the retry backoff in the sync client works. I keep misreading it."),
    assistant(t0 - 299 * MIN, [
      read("src/sync/client.rs"),
      read("src/relay/backoff.rs"),
      text(
        "It is exponential backoff with a cap and a decay:\n\n" +
          "1. The first failure waits **250 ms**; each further failure doubles the wait, up to **16 s**.\n" +
          "2. A connection that stays up for **30 s** resets the delay to 250 ms. A shorter one does not, so a server that accepts and then drops you is still backed off.\n" +
          "3. While the OS reports no network, it does not dial at all and rechecks every 30 s.\n\n" +
          "The part that is easy to misread is `next_delay`: it returns the delay for the *following* attempt and stores it, so the value logged is always one step behind the value slept.",
      ),
    ], { durationMs: 33_000 }),
  ];

  entries[S.tokio] = [
    user(t0 - 2 * 24 * HOUR, "Upgrade tokio to 1.48 and fix whatever breaks."),
    assistant(t0 - 26 * HOUR, [
      edit("Cargo.toml", 1, 1),
      exec("cargo update -p tokio", "Updating tokio v1.44.2 -> v1.48.0"),
      exec("cargo test", "test result: ok. 212 passed; 0 failed"),
      text("Upgraded with no source changes. One deprecation warning remains in `src/relay/socket.rs` (`Interval::tick` with `MissedTickBehavior::Burst` is now the explicit default); I left it for a separate change."),
    ], { durationMs: 96_000 }),
  ];

  entries[S.v1routes] = [
    user(t0 - 6 * 24 * HOUR, "Delete the /v1-legacy routes. Nothing has called them since September."),
    assistant(t0 - 4 * 24 * HOUR, [
      tool({ kind: "search", pattern: "v1-legacy" }, { output: "9 matches in 4 files" }),
      exec("git rm src/routes/legacy.rs", "rm 'src/routes/legacy.rs'"),
      edit("src/routes/mod.rs", 0, 7),
      exec("cargo test", "test result: ok. 205 passed; 0 failed"),
      { kind: "result", id: id("res"), status: "done", summary: "Removed the legacy routes and their tests. Merged as #197.", artifacts: { branch: "halterio/dusty-lark", prUrl: "https://github.com/fennel-labs-halterio-demo/kestrel/pull/197" } },
    ], { durationMs: 142_000 }),
  ];

  // ── working on a Cloud computer: the setup group, then a long command ──
  entries[S.bench] = [
    user(t0 - 14 * MIN, "The ingest benchmark takes nine minutes. Profile it and get it under three.", CLOUD),
    assistant(t0 - 14 * MIN + 2_000, [
      tool({ kind: "unknown", name: "Woke the machine", input: { cloudSetup: "wake" } }),
      tool({ kind: "unknown", name: "Checked out halterio/swift-plover", input: { cloudSetup: "branch", command: "git switch -c halterio/swift-plover" } }),
    ], { deviceId: CLOUD, id: "msg-bench.cloud-setup" }),
    // Its sandbox (fixtures/sandboxes.ts): a run in every outcome, matched by command and time.
    assistant(t0 - 13 * MIN, [
      sandboxRun(BENCH_COMMANDS.profile, { cores: 4 }),
      read("benches/ingest.rs"),
      text("Most of the time is setup, not the code under test: every iteration rebuilds a 40 MB fixture. I’m moving the fixture out of the measured loop and sharing it across iterations."),
      edit("benches/ingest.rs", 22, 31),
      sandboxRun(BENCH_COMMANDS.testIngest),
      sandboxRun(BENCH_COMMANDS.devServer, { background: true }),
      halterio("sandbox_expose", { port: 3000 }),
      sandboxRun(BENCH_COMMANDS.release, { cores: 8 }),
      sandboxRun(BENCH_COMMANDS.gpu, { gpu: true }, true),
      text("The shared fixture works. A GPU sandbox isn’t available yet, so I left the tokenizer as it is."),
    ], { deviceId: CLOUD, durationMs: 188_000 }),
    assistant(t0 - 8 * MIN, [
      sandboxRun(BENCH_COMMANDS.fixtures),
      sandboxRun(BENCH_COMMANDS.verbose),
      halterio("sandbox_status", {}),
      text("The fixture files came back while you were editing the README, so they’re held. Apply them from the sandbox when you’re ready."),
    ], { deviceId: CLOUD, durationMs: 380_000 }),
    user(t0 - 3 * MIN, "Good. Run the whole benchmark once more and report the numbers.", CLOUD),
    assistant(t0 - 170_000, [
      sandboxRun(BENCH_COMMANDS.live, undefined, false, false),
    ], { deviceId: CLOUD, status: "streaming" }),
  ];

  // ── `?demoSandbox=busy`: one session splits its suite over three sandboxes ──
  entries[BUSY_SHARDS] = [
    user(t0 - 16 * MIN, "The end-to-end suite takes twelve minutes. Split it so it runs in parallel.", CLOUD),
    assistant(t0 - 5 * MIN, [
      text("I’ll run three of the four shards side by side, each in a sandbox of its own."),
      sandboxRun(SHARD_COMMANDS.first, { cores: 8 }, false, false),
      sandboxRun(SHARD_COMMANDS.shard3, { cores: 8, sandbox: "shard-3" }, false, false),
      sandboxRun(SHARD_COMMANDS.shard4, { cores: 8, sandbox: "shard-4" }),
    ], { deviceId: CLOUD, status: "streaming" }),
  ];

  // ── host offline: fork, switch and handoff seams ──
  entries[S.coldStart] = [
    { id: id("msg"), role: "system", createdAt: t0 - 2 * 24 * HOUR, deviceId: BOX, parts: [{ kind: "fork", id: id("fork"), sourceChatId: S.detox, sourceTitle: "Write Detox tests for onboarding", seam: { kind: "at", resume: "summary", harness: "cursor" } }] },
    user(t0 - 2 * 24 * HOUR + MIN, "The app crashes on a cold start with no network. The stack trace is in the first Detox run above.", BOX),
    assistant(t0 - 47 * HOUR, [
      read("src/boot/session.ts"),
      text("`restoreSession()` awaits a token refresh before the navigator mounts, and the refresh throws when offline. Nothing catches it, so the root component never renders."),
    ], { deviceId: BOX, durationMs: 40_000 }),
    { id: id("msg"), role: "system", createdAt: t0 - 21 * HOUR, deviceId: BOX, parts: [{ kind: "switch", id: id("sw"), from: "Composer 1", to: "GPT-5.1 Codex", fromHarness: "cursor", toHarness: "codex" }] },
    {
      id: id("msg"),
      role: "system",
      createdAt: t0 - 21 * HOUR + 1000,
      deviceId: BOX,
      parts: [
        {
          kind: "handoff",
          id: id("hand"),
          from: "Cursor",
          to: "Codex",
          fromHarness: "cursor",
          toHarness: "codex",
          brief: {
            goal: "Stop the cold-start crash when the device is offline.",
            summary: "restoreSession() awaits a token refresh that throws without a network. The fix is to treat a failed refresh as signed-in-but-stale and retry in the background.",
            summaryBy: "Cursor",
            files: ["src/boot/session.ts", "src/boot/App.tsx"],
            moreFiles: 2,
            diffStat: "2 files changed, 18 insertions(+), 4 deletions(-)",
            openQuestions: ["Should a stale session show the offline banner at once?"],
          },
        },
      ],
    },
    user(t0 - 21 * HOUR + 2 * MIN, "Carry on from the brief. Yes, show the banner at once.", BOX),
    assistant(t0 - 20 * HOUR, [
      edit("src/boot/session.ts", 14, 3),
      edit("src/boot/App.tsx", 4, 1),
      exec("yarn test boot", "Tests: 9 passed, 9 total"),
      text("A failed refresh now resolves to a stale session and schedules a retry; the offline banner shows as soon as the navigator mounts."),
      { kind: "result", id: id("res"), status: "blocked", summary: "Fixed and unit-tested. I couldn’t run Detox here: build-box has no iOS simulator.", artifacts: { branch: "fix/cold-start", files: ["src/boot/session.ts", "src/boot/App.tsx"] } },
    ], { deviceId: BOX, durationMs: 264_000 }),
  ];

  // ── the same work, continued on the MacBook (DAN-130) ──
  entries[S.coldStartMac] = [
    ...(entries[S.coldStart] ?? []),
    {
      id: id("msg"),
      role: "system",
      createdAt: t0 - 19.5 * HOUR,
      deviceId: MAC,
      parts: [
        {
          kind: "fork",
          id: `fork:${S.coldStartMac}`,
          sourceChatId: S.coldStart,
          sourceTitle: "Crash on cold start when offline",
          seam: {
            kind: "continued",
            resume: "summary",
            harness: "codex",
            origin: { deviceId: BOX, deviceName: "build-box", root: "/home/mara/tidepool-app", cwd: "/home/mara/tidepool-app", branch: "fix/cold-start", commit: "4be1c09d7a52f36e8810cb94d2a7f5e31c6b08af", omitted: 0 },
          },
        },
      ],
    },
    user(t0 - 19 * HOUR, "Run the Detox suite here, there’s a simulator on this one."),
    assistant(t0 - 18 * HOUR, [
      exec("yarn detox test -c ios.sim.debug e2e/boot.e2e.ts", "4 passed"),
      text("All four cold-start tests pass, with the network off too."),
    ], { durationMs: 212_000 }),
  ];

  entries[S.detox] = [
    user(t0 - 4 * HOUR, "Write Detox tests for the three onboarding screens."),
    assistant(t0 - 95 * MIN, [
      tool({ kind: "glob", pattern: "e2e/**/*.e2e.ts" }, { output: "2 files" }),
      write("e2e/onboarding.e2e.ts", 86),
      exec("yarn detox test -c ios.sim.debug e2e/onboarding.e2e.ts", "3 passed"),
      { kind: "image", id: id("img"), path: "/Users/mara/.halterio/uploads/7c2e41aa-onboarding-step-2.png", name: "onboarding-step-2.png", mimeType: "image/png" },
      text("Three tests, one per screen, all passing on the iPhone 16 simulator. The screenshot is the second screen at the point the test taps **Continue**."),
      { kind: "result", id: id("res"), status: "done", summary: "Detox tests for onboarding. Pull request #58 is open.", artifacts: { branch: "halterio/mild-tern", prUrl: "https://github.com/fennel-labs-halterio-demo/tidepool-app/pull/58" } },
    ], { durationMs: 418_000 }),
  ];

  // The Hive. Each bug's first message is the kickoff Halterio sent it: no view shows it.
  entries[S.lead] = [
    user(t0 - 2 * 24 * HOUR, kickoffPrompt("Checkout")),
    assistant(t0 - 2 * 24 * HOUR + 12_000, [text("Hi, I’m Checkout, a lead in your Hive. I plan the work, keep the notes and run a crew of sessions that build, review and research; you steer. What am I for, and what should I start on first?")]),
    user(t0 - 2 * 24 * HOUR + 3 * MIN, "You own the checkout flow in kestrel. Start with the rounding bug in the cart and the VAT for EU orders. Rule: never merge without a review."),
    assistant(t0 - 9 * MIN, [
      tool({ kind: "mcp", server: "halterio", tool: "hive_file", input: { file: "rules", mode: "append" } }, { output: "Saved to RULES.md" }),
      tool({ kind: "mcp", server: "halterio", tool: "create_chats", input: { count: 3 } }, { output: "Started 3 sessions" }),
      text("Saved your rule. Two of the crew are on it; the tax one needs your call on rounding."),
    ], { durationMs: 48_000 }),
    // It proposes a bug (propose_bug): a system entry the host sends to a watcher that knows the part.
    {
      ...assistant(t0 - 8 * MIN, [
        { kind: "hiveProposal", id: "proposal-1", name: "Payments watch", purpose: "Watch the payment provider’s webhooks and keep the retries sane", species: "firefly", spaceIds: [SP_KESTREL, "sp-on-a-laptop-gone"], githubRepos: ["fennel-labs-halterio-demo/payments-sdk"] },
      ]),
      role: "system" as const,
    },
  ];
  entries[S.keeper] = [
    user(t0 - 6 * 24 * HOUR, kickoffPrompt("Docs keeper")),
    assistant(t0 - 6 * 24 * HOUR + 10_000, [text("Hi, I’m Docs keeper. I lead a crew that keeps the docs honest. What should I look after first?")]),
    user(t0 - 5 * HOUR - 2 * MIN, "Make sure every release has a changelog page before we tag it."),
    assistant(t0 - 5 * HOUR, [text("Noted: every release gets a changelog page before the tag.")]),
  ];
  entries[S.fresh] = [user(t0 - 20_000, kickoffPrompt("Release train"))];

  entries[S.quickstart] = [
    user(t0 - 3 * 24 * HOUR, "Rewrite the quickstart for 0.5. It still tells people to install the 0.3 CLI."),
    assistant(t0 - 7 * HOUR, [
      read("docs/quickstart.md"),
      edit("docs/quickstart.md", 48, 61),
      { kind: "htmlPage", id: id("page"), path: "/Users/mara/.halterio/pages/quickstart-preview.html", title: "Quickstart preview" },
      text("The quickstart now starts from the 0.5 installer and takes five steps instead of nine. I rendered a preview page so you can read it as it will look on the site."),
    ], { durationMs: 154_000 }),
  ];

  entries[S.links] = [
    user(t0 - 30 * HOUR, "Find the broken links in the API reference."),
    assistant(t0 - 28 * HOUR, [
      tool({ kind: "glob", pattern: "docs/api/**/*.md" }, { output: "38 files" }),
      tool({ kind: "webFetch", url: "https://docs.fennel-labs-halterio-demo.example/api/ingest" }, { output: "200 OK" }),
      tool({ kind: "webFetch", url: "https://docs.fennel-labs-halterio-demo.example/api/audit-v1" }, { output: "404 Not Found", isError: true }),
      text("Checked 61 of 140 links so far; one is dead (`/api/audit-v1`)."),
    ], { status: "aborted", durationMs: 77_000 }),
  ];

  entries[S.sqlite] = [
    user(t0 - 2 * 24 * HOUR, "Compare SQLite’s WAL mode with the rollback journal for a desktop app that syncs in the background. A chart would help."),
    assistant(t0 - 47 * HOUR, [
      reasoning("The relevant difference for a syncing desktop app is reader/writer concurrency, not raw speed."),
      tool({ kind: "webSearch", query: "SQLite WAL vs rollback journal concurrency checkpoint" }, { output: "5 results" }),
      { kind: "visual", id: id("vis"), path: "/Users/mara/.halterio/visuals/wal-vs-journal.luau", title: "Readers blocked while a writer commits" },
      text(
        "**Use WAL.** With the rollback journal a writer takes an exclusive lock for the whole commit, so a background sync that writes will stall every read the UI makes. In WAL mode readers keep reading the last committed snapshot while the writer appends.\n\n" +
          "Two things to plan for:\n\n" +
          "- The `-wal` file grows until a checkpoint runs. Checkpoint on idle, not on a timer.\n" +
          "- WAL needs shared memory, so the database cannot live on a network share.",
      ),
    ], { durationMs: 58_000 }),
  ];

  entries[S.runners] = [
    user(t0 - 9 * 24 * HOUR, "Move CI to Ubuntu 24.04 runners."),
    assistant(t0 - 8 * 24 * HOUR, [
      edit(".github/workflows/ci.yml", 3, 3),
      text("Switched the three jobs to `ubuntu-24.04`. The pull request was closed in favour of the org-wide runner change."),
    ], { durationMs: 31_000 }),
  ];

  const live = entries[S.relay]?.[3];
  const liveText = live?.parts[live.parts.length - 1];
  return {
    entries,
    relayLive: { entryId: live?.id ?? "", partId: liveText?.id ?? "" },
    contextTokens: {
      [S.relay]: 61_400,
      [S.rateLimit]: 22_900,
      [S.figment]: 148_300,
      [S.audit]: 83_700,
      [S.bench]: 34_100,
      [S.coldStart]: 41_800,
      [S.coldStartMac]: 18_300,
    },
  };
}

/** A subagent's transcript, for the running subagent row in the working session. */
export function demoSubagentTranscript(t0: number): SessionMessageEntry[] {
  return [
    user(t0 - 80_000, "Map every test that uses spawn_relay and say which ones reconnect."),
    assistant(t0 - 78_000, [
      tool({ kind: "search", pattern: "spawn_relay\\(" }, { output: "11 matches in 3 files" }),
      read("tests/relay_reconnect.rs"),
      read("tests/relay_backpressure.rs"),
      text("Eleven call sites in three files. Four tests reconnect: the three in `relay_reconnect.rs` and `drains_queue_after_reconnect` in `relay_backpressure.rs`."),
    ], { status: "streaming" }),
  ];
}

/** The scripted reply to a message sent in the demo: `[delayMs, step]` pairs. */
export function demoReply(prompt: string): { reasoning: string; tools: ToolPart[]; text: string } {
  // A new bug's kickoff: it greets (proto/hive.rs `kickoff_prompt`).
  if (isKickoff(prompt)) {
    const name = /made you, (.*?), a lead in the Hive/.exec(prompt)?.[1] ?? "your new bug";
    return {
      reasoning: "Saying hello and asking what this lead is for.",
      tools: [],
      text: `Hi, I’m ${name}, a lead in your Hive. I plan the work, keep the notes and run a crew of sessions that build, review and research; you steer.\n\nWhat am I for, and what should I start on first?`,
    };
  }
  const subject = prompt.trim().replace(/\s+/g, " ").slice(0, 80);
  return {
    reasoning: "Reading the request and the files it touches before changing anything.",
    tools: [
      tool({ kind: "search", pattern: subject.split(" ").slice(0, 2).join(" ") || "TODO", path: "src" }, { output: "6 matches in 3 files" }),
      read("src/lib.rs"),
      edit("src/lib.rs", 12, 4),
      exec("cargo test", "test result: ok. 213 passed; 0 failed"),
    ],
    text:
      `Done. I looked into “${subject}${prompt.trim().length > 80 ? "…" : ""}” and made the change in \`src/lib.rs\`.\n\n` +
      "- The existing behaviour is covered by a new test.\n- The full suite passes: 213 tests.\n\n" +
      "This is the demo backend, so nothing ran on a real computer. Sign in to run agents on yours.",
  };
}
