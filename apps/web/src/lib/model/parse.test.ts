// The two routes a workspace entity arrives by must parse to the same model value:
// registry rows (epoch ms at the top level, RFC 3339 nested, cleared = absent) and the
// engine's Watch* items (RFC 3339 everywhere, unset = null). specs/registry-and-bff.md §A4,
// specs/relay-surface.md §3.3, crates/proto/src/entities.rs.
import { describe, expect, test } from "bun:test";
import { parseChat, parseChatConfig, parseDevice, parsePullRequestLink, parseRows, parseSession, parseSpace, toMs } from "./parse";

const AT = "2026-11-11T09:14:03Z";
const MS = Date.parse(AT);

describe("parse", () => {
  test("timestamps", () => {
    expect(toMs(AT)).toBe(MS);
    expect(toMs("2026-11-11T09:14:03.250+00:00")).toBe(MS + 250);
    expect(toMs(MS)).toBe(MS);
    expect(toMs(null)).toBeUndefined();
    expect(toMs(undefined)).toBeUndefined();
    expect(toMs("")).toBeUndefined();
    expect(toMs("soon")).toBeUndefined();
    expect(toMs(Number.NaN)).toBeUndefined();
  });

  test("a device: the RPC entity and the registry row agree", () => {
    const rpc = parseDevice({ id: "mac-1", name: "Studio", platform: "macos", lastSeenAt: AT, createdAt: AT, version: "0.5.0", cursorSdkVersion: "1.2.3" });
    const row = parseDevice({ id: "mac-1", name: "Studio", platform: "macos", lastSeenAt: MS, createdAt: MS, version: "0.5.0", cursorSdkVersion: "1.2.3", cursorSdkEngineVersion: "0.5.0", capabilities: [] });
    expect(rpc).toEqual({ id: "mac-1", name: "Studio", platform: "macos", lastSeenAt: MS, createdAt: MS, version: "0.5.0", cursorSdkVersion: "1.2.3", capabilities: [] });
    expect(rpc).toBeDefined();
    expect(row).toEqual(rpc as NonNullable<typeof rpc>);
    // `capabilities` is omitted when empty and `lastSeenAt` may be null.
    expect(parseDevice({ id: "d", name: "", platform: "linux", lastSeenAt: null })).toMatchObject({ name: "", lastSeenAt: undefined, capabilities: [] });
    // A row's SDK version counts only for the engine version that wrote it.
    expect(parseDevice({ id: "d", name: "n", platform: "linux", version: "0.5.0", cursorSdkVersion: "1.2.3", cursorSdkEngineVersion: "0.4.0" })?.cursorSdkVersion).toBeUndefined();
    expect(parseDevice({ id: "d", name: "n" })).toBeUndefined();
    expect(parseDevice(null)).toBeUndefined();
  });

  test("a project", () => {
    expect(parseSpace({ id: "sp", deviceId: "mac", path: "/src/app", createdAt: AT, gitCheckedAt: AT, name: null })).toEqual({
      id: "sp",
      deviceId: "mac",
      path: "/src/app",
      name: undefined,
      gitDetected: false,
      gitCheckedAt: MS,
      checkoutId: undefined,
      repositoryId: undefined,
      githubRepo: undefined,
      createdAt: MS,
    });
    expect(parseSpace({ id: "sp", deviceId: "mac", path: "/src/app", gitDetected: true })?.createdAt).toBe(0);
    expect(parseSpace({ id: "sp", path: "/src/app" })).toBeUndefined();
  });

  test("a session row from the engine and from the registry", () => {
    const config = { harness: "claude-code", model: null, reasoning: "high", modelOptions: {}, sandbox: "workspace-write" };
    const source = { checkoutId: "co", repoRoot: "/r", cwd: "/r", branch: "main", observedAt: AT };
    const rpc = parseChat({ id: "c1", deviceId: "mac", title: null, archived: false, cwd: "/r", branch: null, checkoutId: null, sourceContext: source, config, lastMessagePreview: null, lastMessageAt: AT, createdAt: AT, lastSeenAt: null, roomGen: 2 });
    const row = parseChat({ id: "c1", deviceId: "mac", cwd: "/r", sourceContext: source, config, lastMessageAt: MS, createdAt: MS, roomGen: 2 });
    expect(row).toBeDefined();
    expect(rpc).toEqual(row as NonNullable<typeof row>);
    expect(rpc).toMatchObject({ archived: false, title: undefined, branch: undefined, lastMessageAt: MS, createdAt: MS, lastSeenAt: undefined, sourceContext: { branch: "main", observedAt: MS } });
    // A blank title or branch is no title or branch.
    expect(parseChat({ id: "c", deviceId: "d", title: "", branch: "" })).toMatchObject({ title: undefined, branch: undefined, createdAt: 0, archived: false });
    expect(parseChat({ deviceId: "d" })).toBeUndefined();
  });

  test("a continuation's links: RFC 3339 on both routes, and an unreadable one costs only the link", () => {
    const link = { chatId: "c2", deviceId: "box", deviceName: "Studio", title: "Fix login", at: AT };
    expect(parseChat({ id: "c1", deviceId: "mac", continuedFrom: link, continuedTo: { ...link, dismissedAt: AT } })).toMatchObject({
      continuedFrom: { chatId: "c2", deviceId: "box", deviceName: "Studio", title: "Fix login", at: MS, dismissedAt: undefined },
      continuedTo: { chatId: "c2", at: MS, dismissedAt: MS },
    });
    expect(parseChat({ id: "c1", deviceId: "mac", continuedFrom: { chatId: "c2", deviceId: "box", at: AT } })?.continuedFrom).toMatchObject({ deviceName: "", title: "" });
    for (const bad of [null, "c2", { chatId: "c2", deviceId: "box" }, { deviceId: "box", at: AT }]) {
      expect(parseChat({ id: "c1", deviceId: "mac", continuedTo: bad })).toMatchObject({ id: "c1", continuedTo: undefined });
    }
  });

  test("an undecodable config degrades to no config and keeps the row", () => {
    expect(parseChatConfig({ harness: "claude-code", model: "m", reasoning: null, sandbox: "read-only", account: "acct" })).toEqual({
      harness: "claude-code",
      model: "m",
      reasoning: null,
      modelOptions: {},
      sandbox: "read-only",
      account: "acct",
    });
    expect(parseChatConfig({ harness: "from-the-future", model: null, reasoning: null, sandbox: "workspace-write" })).toBeUndefined();
    expect(parseChatConfig({ harness: "codex", model: null, reasoning: "galactic", sandbox: "workspace-write" })).toBeUndefined();
    expect(parseChat({ id: "c", deviceId: "d", config: { harness: "from-the-future" } })).toMatchObject({ id: "c", config: undefined });
  });

  test("live status: nested timestamps are RFC 3339 on both routes", () => {
    const nested = {
      lastTurnOutcome: { status: "errored", finishedAt: AT, limit: { state: "waiting", resetsAt: AT } },
      terminalActivity: { terminalId: "t1", updatedAt: AT, report: { id: "p", state: "done", kind: "question", progress: 40, title: "Build" } },
    };
    const rpc = parseSession({ chatId: "c1", deviceId: "mac", status: "awaitingInput", startedAt: AT, updatedAt: AT, runningSubagents: 2, lastCompletedTurn: null, ...nested });
    const row = parseSession({ chatId: "c1", deviceId: "mac", status: "awaitingInput", startedAt: MS, updatedAt: MS, runningSubagents: 2, ...nested });
    expect(row).toBeDefined();
    expect(rpc).toEqual(row as NonNullable<typeof row>);
    expect(rpc).toEqual({
      chatId: "c1",
      deviceId: "mac",
      status: "awaitingInput",
      lastCompletedTurn: undefined,
      lastTurnOutcome: { status: "errored", finishedAt: MS, limit: { state: "waiting", resetsAt: MS } },
      terminalActivity: { terminalId: "t1", updatedAt: MS, report: { id: "p", state: "done", kind: "question", progress: 40, title: "Build" } },
      startedAt: MS,
      updatedAt: MS,
      runningSubagents: 2,
    });
    expect(parseSession({ chatId: "c", deviceId: "d", status: "idle", startedAt: null })).toMatchObject({ updatedAt: 0, runningSubagents: 0, startedAt: undefined });
    expect(parseSession({ chatId: "c", deviceId: "d", status: "dancing" })).toBeUndefined();
  });

  test("pull-request links and lenient lists", () => {
    const summary = { provider: "github", number: 7, title: "T", url: "https://github.com/a/b/pull/7", state: "open" as const, baseRef: "main", headRef: "x" };
    expect(parsePullRequestLink({ chatId: "c", url: summary.url, source: "agent", linkedAt: MS, summary })).toEqual({ chatId: "c", url: summary.url, source: "agent", linkedAt: MS, summary });
    expect(parsePullRequestLink({ chatId: "c", url: summary.url, source: "sideways" })).toBeUndefined();
    expect(parseRows([{ id: "a", deviceId: "d" }, { nope: true }, 3], parseChat).map((c) => c.id)).toEqual(["a"]);
    expect(parseRows("not a list", parseChat)).toEqual([]);
  });
});
