/** Railway's adapter over an in-memory Railway (railway-fake.ts). The life
 * every provider's machine has is in sandbox-providers.test.ts. */
import { describe, expect, it } from "vitest";
import {
  RailwayProvider,
  railway,
  railwayAwakeCommand,
  railwayErrorKind,
  railwaySizes,
  railwayState,
  railwayStopCommand,
  type RailwayConfig
} from "../../src/cloud/providers/railway";
import type { CreateSandbox } from "../../src/cloud/sandbox-provider";
import { FakeRailway, GATEWAY, railwayFailure, railwayJson, type FakeCall } from "./railway-fake";

const ADA = { id: "ws-ada", name: "Ada’s projects", plan: "HOBBY" };

const service = (config: Partial<RailwayConfig> = {}, plan = "HOBBY") => {
  const api = new FakeRailway().account("rw_ada", "ada@example.com", { ...ADA, plan });
  const slept: number[] = [];
  const as = (more: Partial<RailwayConfig> = {}) =>
    new RailwayProvider({
      token: "rw_ada",
      workspace: ADA.id,
      fetch: api.fetch,
      sleep: async (ms) => void slept.push(ms),
      ...config,
      ...more
    });
  return { api, slept, as, provider: as() };
};

const REQUEST: CreateSandbox = {
  idempotencyKey: "sb-x-1",
  name: "halterio-sb-x-1",
  env: { HALTERIO_CLOUD_SANDBOX: "sb-x" },
  machine: "default",
  ttlSeconds: 21_600,
  ports: [28655, 3000],
  labels: { halterio: "sandbox", "halterio-id": "sb-x" },
  base: true
};

const asked = (api: FakeRailway): string[] => api.calls.map((c) => c.what);

/** A machine that runs. */
const running = async (s: ReturnType<typeof service>): Promise<string> => {
  const { sandboxId } = await s.provider.create(REQUEST);
  await s.provider.get(sandboxId);
  s.api.calls.length = 0;
  return sandboxId;
};

describe("Railway create", () => {
  it("makes Halterio’s own project once, and the sandbox in it", async () => {
    const s = service();
    // The person's own project of that name is not Halterio's.
    s.api.project(ADA.id, "halterio", "My app");
    const { sandboxId, createdAt } = await s.provider.create(REQUEST);
    expect(createdAt).toBe(Date.parse("2026-12-22T10:00:00Z"));
    expect(asked(s.api)).toEqual(["projects", "projectCreate", "projects", "sandboxCreate"]);
    expect(s.api.projects.map((p) => p.name)).toEqual(["halterio", "Halterio Cloud"]);

    const [sandbox] = s.api.sandboxes.values();
    expect(sandboxId).toBe(`${s.api.projects[1]!.environmentId}:${sandbox!.id}`);
    expect(sandbox!.input).toEqual({
      environmentId: s.api.projects[1]!.environmentId,
      name: "halterio-sb-x-1",
      networkIsolation: "PRIVATE",
      publicDomains: [{ port: 28655 }, { port: 3000 }],
      resources: { cpu: 4, memoryGB: 8 },
      sleepAfterIdleMinutes: 1,
      destroyAfterIdleMinutes: 43_200,
      variables: { HALTERIO_CLOUD_SANDBOX: "sb-x", HALTERIO_TTL_SECONDS: "21600" }
    });
    const headers = s.api.calls[0]!.headers;
    expect(headers.get("authorization")).toBe("Bearer rw_ada");

    // The next one goes to the same project.
    await s.provider.create({ ...REQUEST, name: "halterio-sb-y-1" });
    expect(s.api.projects).toHaveLength(2);
  });

  it("goes straight to a project it knows, and to a new one when that is gone", async () => {
    const s = service();
    const known = s.api.project(ADA.id, "Halterio Cloud", "Halterio makes its Cloud sandboxes here.");
    await s.as({ environment: known.environmentId }).create(REQUEST);
    expect(asked(s.api)).toEqual(["sandboxCreate"]);

    s.api.projects.length = 0;
    const { sandboxId } = await s.as({ environment: known.environmentId }).create({ ...REQUEST, name: "halterio-sb-y-1" });
    expect(s.api.projects).toHaveLength(1);
    expect(sandboxId.startsWith(`${s.api.projects[0]!.environmentId}:`)).toBe(true);
  });

  it("uses the oldest project when two creates each made one", async () => {
    const s = service();
    const mark = "Halterio makes its Cloud sandboxes here.";
    s.api.project(ADA.id, "Halterio Cloud", mark, "2026-12-02T00:00:00Z");
    const oldest = s.api.project(ADA.id, "Renamed", mark, "2026-12-01T00:00:00Z");
    expect((await s.provider.create(REQUEST)).sandboxId.startsWith(`${oldest.environmentId}:`)).toBe(true);
  });

  it("finds the machine an earlier try made, whether its name is taken or the reply was lost", async () => {
    const s = service();
    const { sandboxId } = await s.provider.create(REQUEST);
    expect((await s.provider.create(REQUEST)).sandboxId).toBe(sandboxId);

    // Made, but the connection broke before the answer.
    let lost = false;
    const lossy = new RailwayProvider({
      token: "rw_ada",
      workspace: ADA.id,
      fetch: async (url, init) => {
        const reply = await s.api.fetch(url, init);
        if (!lost && s.api.calls.at(-1)!.what === "sandboxCreate") {
          lost = true;
          throw new TypeError("connection reset");
        }
        return reply;
      }
    });
    const made = await lossy.create({ ...REQUEST, name: "halterio-sb-z-1" });
    expect(lost).toBe(true);
    expect([...s.api.sandboxes.values()].filter((b) => b.input.name === "halterio-sb-z-1").map((b) => `${b.environmentId}:${b.id}`)).toEqual([made.sandboxId]);
  });

  it("passes on what Railway says about the plan, with a link to change it", async () => {
    const s = service({}, "FREE");
    s.api.project(ADA.id, "My app");
    await expect(s.provider.create(REQUEST)).rejects.toMatchObject({
      kind: "refused",
      message: expect.stringContaining("Please upgrade"),
      billingUrl: "https://railway.com/workspace/plans"
    });
  });
});

describe("Railway up and asleep", () => {
  it("quiets the machine to stop it, and takes the minute in which nothing changes", async () => {
    const s = service();
    const id = await running(s);
    await s.provider.stop(id);
    expect(s.api.commands.at(-1)!.body).toMatchObject({ command: railwayStopCommand(), wait: true, timeoutSec: 35 });
    expect(s.slept).toHaveLength(1);
    // The sandbox workflow gives a stop after a failure one minute.
    expect(s.slept[0]).toBeGreaterThan(40_000);
    expect(s.slept[0]).toBeLessThanOrEqual(45_000);
    expect(await s.provider.get(id)).toEqual({ state: "ready" });
    expect(await s.provider.get(id)).toEqual({ state: "stopped" });

    // A command would boot it: a second stop runs none.
    const before = s.api.commands.length;
    await s.provider.stop(id);
    expect(s.api.commands).toHaveLength(before);
    expect(await s.provider.get(id)).toEqual({ state: "stopped" });
  });

  it("boots with the command that keeps it up", async () => {
    const s = service();
    const id = await running(s);
    await s.provider.stop(id);
    await s.provider.get(id);
    await s.provider.resume(id, { ttlSeconds: 7200 });
    expect(s.api.commands.at(-1)!.body).toEqual({ command: railwayAwakeCommand("start", 7200), sessionName: expect.stringMatching(/^halterio-awake-/) });
    expect(await s.provider.get(id)).toEqual({ state: "ready" });
    await s.provider.extendTtl(id, 3600);
    expect(s.api.commands.at(-1)!.body.command).toBe(railwayAwakeCommand("extend", 3600));
  });

  it("does not stop one that isn’t up yet", async () => {
    const s = service();
    const { sandboxId } = await s.provider.create(REQUEST);
    await expect(s.provider.stop(sandboxId)).rejects.toMatchObject({ kind: "conflict", providerCode: "creating" });
  });

  it("says why a sandbox failed", async () => {
    const s = service();
    const id = await running(s);
    Object.assign([...s.api.sandboxes.values()][0]!, { status: "FAILED", failureReason: "OUT_OF_CAPACITY" });
    expect(await s.provider.get(id)).toEqual({ state: "error", error: "Railway couldn’t run it (OUT_OF_CAPACITY)." });
  });

  it("maps every status, and an unknown one to still starting", () => {
    expect(["CREATING", "RUNNING", "SLEEPING", "FAILED", "DESTROYING", "DESTROYED", "NEW"].map(railwayState)).toEqual([
      "provisioning",
      "ready",
      "stopped",
      "error",
      "deleted",
      "deleted",
      "provisioning"
    ]);
  });
});

describe("Railway commands", () => {
  it("keeps the machine up for what installs, not for what only looks", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = (command) => (command === "look" ? { stdout: "{}", stderr: "w", exitCode: 3 } : {});
    expect(await s.provider.exec(id, { command: "look", timeoutSeconds: 30 })).toEqual({ exitCode: 3, stdout: "{}", stderr: "w", timedOut: false });
    expect(s.api.commands.map((c) => c.body.command)).toEqual(["look"]);
    await s.provider.exec(id, { command: "install", timeoutSeconds: 600 });
    expect(s.api.commands.map((c) => c.body.command)).toEqual(["look", railwayAwakeCommand("keep"), "install"]);
    // One session token serves them all, and no command costs a GraphQL request.
    expect(asked(s.api)).toEqual(["shell", "POST /http/exec", "POST /http/exec", "POST /http/exec"]);
    expect(s.api.calls[1]!.headers.get("authorization")).toMatch(/^Bearer session-/);
  });

  it("waits for a long command, then reads its log", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = () => ({ waits: 3, stdout: "a\nb", stderr: "c", exitCode: 0 });
    expect(await s.provider.exec(id, { command: "slow", timeoutSeconds: 30 })).toEqual({ exitCode: 0, stdout: "a\nb", stderr: "c", timedOut: false });
    expect(asked(s.api).slice(1)).toEqual([
      "POST /http/exec",
      "GET /http/exec/run",
      "GET /http/exec/run",
      "GET /http/exec/run",
      "GET /http/exec/run/logs"
    ]);
  });

  it("reports a command Railway ended, without an exit code", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = () => ({ exitCode: -1, timedOut: true });
    expect(await s.provider.exec(id, { command: "x", timeoutSeconds: 1 })).toMatchObject({ exitCode: null, timedOut: true });
  });

  it("sends a command again under the same name after a hiccup, and asks for a new session when one ran out", async () => {
    const s = service();
    const id = await running(s);
    const hiccups = [
      () => railwayJson(502, { error: "routing_failed", message: "try again" }),
      () => new Response("slow down", { status: 429, headers: { "retry-after": "9" } }),
      () => railwayJson(401, { error: "unauthorized", message: "expired" })
    ];
    s.api.intercept = (call) => (call.url.startsWith(GATEWAY) ? hiccups.shift()?.() : undefined);
    expect((await s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).exitCode).toBe(0);
    const names = s.api.calls.filter((c) => c.url.startsWith(GATEWAY)).map((c) => c.body.sessionName);
    expect(names).toHaveLength(4);
    expect(new Set(names).size).toBe(1);
    expect(s.slept).toEqual([2000, 9000, 6000]);
    expect(asked(s.api).filter((w) => w === "shell")).toHaveLength(2);
    expect(s.api.commands).toHaveLength(1);
  });

  it("gives a session that keeps failing back as worth another try, never as a dead credential", async () => {
    const s = service();
    const id = await running(s);
    s.api.intercept = (call) => (call.url.startsWith(GATEWAY) ? railwayJson(401, { error: "unauthorized" }) : undefined);
    await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).rejects.toMatchObject({ kind: "retryable" });
  });

  it("sends no command to an address that isn’t Railway’s", async () => {
    const s = service();
    const id = await running(s);
    for (const baseUrl of ["https://ssh.railway.com.evil.test", "http://ssh.railway.com:2226", 5]) {
      s.api.intercept = (call) => (call.what === "shell" ? railwayJson(200, { token: "t", baseUrl, expiresInSec: 300 }) : undefined);
      await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).rejects.toMatchObject({ kind: "retryable" });
    }
    expect(asked(s.api)).toEqual(["shell", "shell", "shell"]);
  });
});

describe("Railway addresses", () => {
  it("gives the address of a port declared at create, once it is published", async () => {
    const s = service();
    const { sandboxId } = await s.provider.create(REQUEST);
    await expect(s.provider.hostPort(sandboxId, 3000)).rejects.toMatchObject({ kind: "retryable" });
    expect(await s.provider.hostPort(sandboxId, 3000)).toMatch(/^https:\/\/p3000-sbx-\d+\.up\.railway\.app$/);
    await expect(s.provider.hostPort(sandboxId, 9999)).rejects.toMatchObject({ kind: "refused", message: expect.stringContaining("9999") });
  });
});

describe("Railway errors", () => {
  it("maps each answer to a kind", () => {
    const cases: [number, string, string, number, string][] = [
      [401, "", "", 0, "auth"],
      [402, "", "Pay", 0, "refused"],
      [403, "", "No", 0, "refused"],
      [404, "", "", 0, "notFound"],
      [409, "", "Busy", 0, "conflict"],
      [429, "", "", 30, "retryable"],
      [429, "", "", 1800, "refused"],
      [500, "", "", 0, "retryable"],
      [503, "", "usage service unavailable", 0, "retryable"],
      [400, "GRAPHQL_VALIDATION_FAILED", "Unknown field", 0, "fatal"],
      [200, "BAD_USER_INPUT", "Invalid name", 0, "fatal"],
      [200, "INTERNAL_SERVER_ERROR", "Problem processing request", 0, "retryable"],
      [200, "INTERNAL_SERVER_ERROR", "Rate limit exceeded", 0, "retryable"],
      [200, "INTERNAL_SERVER_ERROR", "Sandbox not found", 0, "notFound"],
      [200, "INTERNAL_SERVER_ERROR", "Your trial has expired", 0, "refused"],
      [200, "INTERNAL_SERVER_ERROR", "You have reached the limit of 10 sandboxes", 0, "refused"]
    ];
    for (const [status, code, message, wait, kind] of cases) expect(railwayErrorKind(status, code, message, wait), `${status} ${message}`).toBe(kind);
  });

  it("says when an hour’s requests are used up", async () => {
    const s = service();
    const id = await running(s);
    s.api.intercept = () => new Response("Too many", { status: 429, headers: { "retry-after": "1500" } });
    await expect(s.provider.get(id)).rejects.toMatchObject({
      kind: "refused",
      message: "Railway takes only so many requests an hour from your account. Try again in 25 minutes.",
      billingUrl: "https://railway.com/workspace/plans"
    });
    s.api.intercept = () => new Response("Too many", { status: 429, headers: { "retry-after": "20" } });
    await expect(s.provider.get(id)).rejects.toMatchObject({ kind: "retryable" });
  });

  it("finds out what “Not Authorized” means", async () => {
    const s = service();
    const id = await running(s);
    // This one thing isn't allowed: the machine is not gone.
    s.api.intercept = (call) => (call.what === "sandbox" ? railwayFailure("Not Authorized") : undefined);
    await expect(s.provider.get(id)).rejects.toMatchObject({ kind: "refused", providerCode: "forbidden" });
    s.api.intercept = () => undefined;

    // The person took the workspace away from Halterio.
    s.api.account("rw_ada", "ada@example.com", { id: "ws-other", name: "Other", plan: "PRO" });
    await expect(s.provider.get(id)).rejects.toMatchObject({ kind: "refused", message: expect.stringContaining("tick one") });
    s.api.account("rw_ada", "ada@example.com", ADA);

    // The project was deleted, and the machine with it.
    s.api.projects.length = 0;
    expect(await s.provider.get(id)).toEqual({ state: "deleted" });
    await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).rejects.toMatchObject({ kind: "notFound" });

    s.api.tokens.clear();
    await expect(s.provider.get(id)).rejects.toMatchObject({ kind: "auth" });
    await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).rejects.toMatchObject({ kind: "auth" });
  });

  it("never carries the token", async () => {
    const s = service();
    const id = await running(s);
    const answers: ((call: FakeCall) => Response)[] = [
      () => railwayJson(500, { error: "x" }),
      () => new Response("<html>", { status: 200 }),
      () => railwayFailure("Problem"),
      () => {
        throw new Error("Bearer rw_ada");
      }
    ];
    for (const answer of answers) {
      s.api.intercept = answer;
      const error = (await s.provider.get(id).catch((e: unknown) => e)) as Error;
      expect(error).toMatchObject({ name: "SandboxError", kind: "retryable" });
      expect(`${error.message} ${JSON.stringify(error)}`).not.toContain("rw_ada");
    }
  });
});

describe("Railway accounts", () => {
  const verify = (api: FakeRailway, token: string) => new RailwayProvider({ token, fetch: api.fetch }).account();

  it("reads who it is, the plan’s sizes and where Halterio’s project is", async () => {
    const api = new FakeRailway().account("rw", "ada@example.com", { id: "ws-1", name: "Work", plan: "PRO" }, { ...ADA });
    expect(await verify(api, "rw")).toMatchObject({
      accountKey: "ws-1",
      account: "ada@example.com (Work)",
      capabilities: { supervisor: "none", ports: "fixed", screen: false, sizes: railwaySizes("PRO") },
      context: { workspace: "ws-1" }
    });
    // Verifying makes nothing.
    expect(api.projects).toHaveLength(0);

    const home = api.project(ADA.id, "Halterio Cloud", "Halterio makes its Cloud sandboxes here.");
    expect(await verify(api, "rw")).toMatchObject({ accountKey: ADA.id, context: { workspace: ADA.id, environment: home.environmentId } });
  });

  it("checks a connection in the workspace it was made with", async () => {
    const api = new FakeRailway().account("rw", "ada@example.com", { id: "ws-1", name: "Work", plan: "PRO" }, { ...ADA });
    api.project("ws-1", "Halterio Cloud", "Halterio makes its Cloud sandboxes here.");
    const check = (workspace: string) => new RailwayProvider({ token: "rw", workspace, fetch: api.fetch }).account();
    expect(await check(ADA.id)).toMatchObject({ accountKey: ADA.id, context: { workspace: ADA.id } });
    await expect(check("ws-gone")).rejects.toMatchObject({ kind: "refused" });
  });

  it("takes a workspace token, which has no person", async () => {
    const api = new FakeRailway().account("rw", undefined, { ...ADA });
    expect(await verify(api, "rw")).toMatchObject({ accountKey: ADA.id, account: "Ada’s projects", capabilities: { sizes: railwaySizes("HOBBY") } });
  });

  it("says that the free plan’s one project is taken", async () => {
    const api = new FakeRailway().account("rw", "ada@example.com", { ...ADA, plan: "FREE" });
    const free = await verify(api, "rw");
    expect(free.problem).toBeUndefined();
    // 100 requests an hour there, a thousand and more on the others.
    expect(free.capabilities.pollSeconds).toBeGreaterThanOrEqual(15);
    const paid = await verify(new FakeRailway().account("rw", "ada@example.com", { ...ADA }), "rw");
    expect(paid.capabilities.pollSeconds).toBeUndefined();
    expect(free.capabilities.sizes).toEqual([{ id: "small", vcpu: 2, memoryGb: 2, price: "Up to $0.17 an hour" }]);
    api.project(ADA.id, "My app");
    expect((await verify(api, "rw")).problem?.billingUrl).toBe("https://railway.com/workspace/plans");
  });

  it("refuses a dead token and one with no workspace", async () => {
    const api = new FakeRailway().account("rw", "ada@example.com");
    await expect(verify(api, "nonsense")).rejects.toMatchObject({ kind: "auth" });
    await expect(verify(api, "rw")).rejects.toMatchObject({ kind: "refused", message: expect.stringContaining("tick one") });
  });

  it("is offered for sandboxes only", () => {
    expect(railway.info).toMatchObject({ uses: ["sandboxes"], connect: ["browser", "key"] });
  });
});
