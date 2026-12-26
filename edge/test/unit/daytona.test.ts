/** Daytona's adapter over an in-memory Daytona (daytona-fake.ts). The life
 * every provider's machine has is in sandbox-providers.test.ts. */
import { describe, expect, it } from "vitest";
import { DAYTONA_SIZES, DaytonaProvider, daytona, daytonaCapabilities, daytonaErrorKind, daytonaState, type DaytonaConfig } from "../../src/cloud/providers/daytona";
import type { CreateSandbox } from "../../src/cloud/sandbox-provider";
import { FakeDaytona, TOOLBOX, daytonaFailure, daytonaJson } from "./daytona-fake";

const ALL = ["read:sandboxes", "write:sandboxes", "delete:sandboxes"];

const service = (config: Partial<DaytonaConfig> = {}) => {
  const api = new FakeDaytona().key("dtn_ada", "Ada", "Default");
  return { api, provider: new DaytonaProvider({ apiKey: "dtn_ada", fetch: api.fetch, ...config }) };
};

const REQUEST: CreateSandbox = {
  idempotencyKey: "sb-x-1",
  name: "halterio-sb-x-1",
  env: { HALTERIO_CLOUD_SANDBOX: "sb-x" },
  machine: "default",
  ttlSeconds: 21_600,
  ports: [],
  labels: { halterio: "sandbox", "halterio-id": "sb-x" },
  base: true
};

const asked = (api: FakeDaytona): string[] => api.calls.map((c) => `${c.method} ${c.path}`);

/** A machine that runs. */
const running = async (s: ReturnType<typeof service>): Promise<string> => {
  const { sandboxId } = await s.provider.create(REQUEST);
  s.api.sandboxes.get(sandboxId)!.status = "running";
  s.api.calls.length = 0;
  return sandboxId;
};

describe("Daytona lifecycle", () => {
  it("creates a sandbox that is kept, and says so in every value whose default deletes", async () => {
    const { api, provider } = service();
    const { sandboxId } = await provider.create(REQUEST);
    const [call] = api.calls;
    expect(call!.url.href).toBe("https://api.daytona.com/sandboxes");
    expect(call!.headers.get("authorization")).toBe("Bearer dtn_ada");
    expect(call!.body).toEqual({
      idempotency_key: "sb-x-1",
      name: "halterio-sb-x-1",
      labels: { halterio: "sandbox", "halterio-id": "sb-x" },
      env: { HALTERIO_CLOUD_SANDBOX: "sb-x" },
      persistent: true,
      lifecycle_policy: { timeout_seconds: 21_600, on_timeout: "stop", idle_expiry_seconds: -1, wake_on_request: false },
      // 4 vCPUs are 2 of Daytona's cores.
      cores_max: 2,
      memory_max_mib: 8192,
      wait_seconds: 0
    });
    expect(sandboxId).toBe([...api.sandboxes.keys()][0]);
  });

  it("gets the same sandbox back after a lost reply", async () => {
    const { api } = service();
    let lose = true;
    const provider = new DaytonaProvider({
      apiKey: "dtn_ada",
      fetch: async (url, init) => {
        const reply = await api.fetch(url, init);
        if (lose) {
          lose = false;
          throw new TypeError("connection reset");
        }
        return reply;
      }
    });
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "retryable" });
    const { sandboxId } = await provider.create(REQUEST);
    expect([...api.sandboxes.keys()]).toEqual([sandboxId]);
    await expect(provider.create({ ...REQUEST, machine: "small" })).rejects.toMatchObject({ kind: "conflict", providerCode: "IDEMPOTENCY_KEY_REUSED" });
  });

  it("never runs longer than the organization allows", async () => {
    const s = service({ capabilities: daytonaCapabilities({ sandbox_timeout: { max_seconds: 3600 } }) });
    const id = await running(s);
    expect(s.api.sandboxes.get(id)!.timeoutSeconds).toBe(3600);
    await s.provider.extendTtl(id, 600);
    expect(s.api.calls.at(-1)).toMatchObject({ method: "PATCH", path: "/sandboxes/{id}/lifecycle-policy", body: { timeout_seconds: 600 } });
    // It can't be turned off: "never" is the longest there is.
    await s.provider.extendTtl(id, null);
    expect(s.api.sandboxes.get(id)!.timeoutSeconds).toBe(3600);
  });

  it("starts the timer again before the sandbox", async () => {
    const s = service();
    const id = await running(s);
    s.api.sandboxes.get(id)!.status = "stopped";
    await s.provider.resume(id, { ttlSeconds: 7200 });
    expect(asked(s.api)).toEqual(["PATCH /sandboxes/{id}/lifecycle-policy", "POST /sandboxes/{id}/start"]);
    expect(s.api.sandboxes.get(id)).toMatchObject({ timeoutSeconds: 7200, status: "booting" });
    // Asked again after a lost reply: it is on its way.
    await s.provider.resume(id, { ttlSeconds: 7200 });
  });

  it("stops once, and leaves a conflict that isn’t its own to the caller", async () => {
    const s = service();
    const id = await running(s);
    await s.provider.stop(id);
    await s.provider.stop(id);
    s.api.sandboxes.get(id)!.status = "booting";
    await expect(s.provider.stop(id)).rejects.toMatchObject({ kind: "conflict" });
  });

  it("maps every status, and an unknown one to still starting", async () => {
    const states: Record<string, string> = {
      queued: "provisioning",
      pending: "provisioning",
      assigned: "provisioning",
      booting: "provisioning",
      running: "ready",
      pausing: "stopping",
      paused: "stopped",
      stopping: "stopping",
      stopped: "stopped",
      deleting: "deleted",
      deleted: "deleted",
      failed: "error",
      lost: "error",
      new: "provisioning"
    };
    for (const [status, state] of Object.entries(states)) expect(daytonaState(status), status).toBe(state);
    const s = service();
    const id = await running(s);
    Object.assign(s.api.sandboxes.get(id)!, { status: "failed", error: "no\ncapacity" });
    expect(await s.provider.get(id)).toEqual({ state: "error", error: "no capacity" });
  });
});

describe("Daytona commands", () => {
  it("runs a command in the sandbox’s own toolbox", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = () => ({
      exitCode: 3,
      frames: [
        { channel: "stdout", data: "a" },
        { channel: "stderr", data: "w" },
        { channel: "stdout", data: "b" }
      ]
    });
    expect(await s.provider.exec(id, { command: "x", timeoutSeconds: 30 })).toEqual({ exitCode: 3, stdout: "ab", stderr: "w", timedOut: false });
    expect(asked(s.api)).toEqual(["GET /sandboxes/{id}", "POST /toolbox/{id}/processes", "GET /toolbox/{id}/processes/{pid}/logs"]);
    const [, post] = s.api.calls;
    expect(post!.url.href).toBe(`${TOOLBOX}/${id}/processes?waitMs=50000&logs=text`);
    expect(post!.body).toEqual({ kind: "exec", shellCommand: "x", timeoutMs: 30_000 });
    expect(post!.headers.get("authorization")).toBe("Bearer dtn_ada");
  });

  it("waits for a long one, then reads all it said", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = () => ({ waits: 2, frames: [{ channel: "stdout", data: "done" }] });
    expect(await s.provider.exec(id, { command: "x", timeoutSeconds: 600 })).toEqual({ exitCode: 0, stdout: "done", stderr: "", timedOut: false });
    expect(s.api.processes).toHaveLength(1);
    expect(asked(s.api).slice(2)).toEqual([
      "GET /toolbox/{id}/processes/{pid}/wait",
      "GET /toolbox/{id}/processes/{pid}",
      "GET /toolbox/{id}/processes/{pid}/wait",
      "GET /toolbox/{id}/processes/{pid}",
      "GET /toolbox/{id}/processes/{pid}/logs"
    ]);
  });

  it("reports a command Daytona ended", async () => {
    const s = service();
    const id = await running(s);
    s.api.answer = () => ({ exitCode: undefined, reason: "timed_out" });
    expect(await s.provider.exec(id, { command: "x", timeoutSeconds: 1 })).toMatchObject({ exitCode: null, timedOut: true });
  });

  it("runs none on a sandbox that isn’t up", async () => {
    const s = service();
    const id = await running(s);
    for (const [status, kind] of [
      ["booting", "retryable"],
      ["stopped", "conflict"],
      ["deleted", "notFound"]
    ] as const) {
      s.api.sandboxes.get(id)!.status = status;
      await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 1 }), status).rejects.toMatchObject({ kind });
    }
    expect(s.api.processes).toHaveLength(0);
  });

  it("sends the key over https only", async () => {
    const s = service();
    const id = await running(s);
    for (const toolbox_proxy_url of ["http://proxy.test/toolbox", "https://a:b@proxy.test", undefined]) {
      s.api.calls.length = 0;
      s.api.intercept = () => daytonaJson(200, { id, status: "running", toolbox_proxy_url });
      await expect(s.provider.exec(id, { command: "x", timeoutSeconds: 1 })).rejects.toMatchObject({ kind: "retryable" });
      expect(s.api.calls).toHaveLength(1);
    }
  });
});

describe("Daytona addresses", () => {
  it("publishes a port and gives its address as Daytona spells it", async () => {
    const s = service();
    const id = await running(s);
    expect(await s.provider.hostPort(id, 28655)).toBe(`https://28655-uuid-of-${id}.preview.daytona.test`);
    expect(s.api.calls[0]).toMatchObject({ method: "PUT", path: "/sandboxes/{id}/ports/28655", body: { public: true } });
  });
});

describe("Daytona errors", () => {
  it("maps each answer to a kind", () => {
    const cases: [number, string, string][] = [
      [400, "BAD_REQUEST", "fatal"],
      [401, "UNAUTHORIZED", "auth"],
      [402, "ORG_SUSPENDED", "refused"],
      [402, "PROJECT_BUDGET_EXCEEDED", "refused"],
      [403, "FORBIDDEN", "refused"],
      [403, "SANDBOX_ABUSE_HOLD", "refused"],
      [404, "NOT_FOUND", "notFound"],
      [409, "CONFLICT", "conflict"],
      [409, "SANDBOX_NOT_RUNNING", "conflict"],
      [409, "SANDBOX_TRANSITION_IN_PROGRESS", "retryable"],
      [409, "DISK_NOT_READY", "retryable"],
      [429, "RATE_LIMITED", "retryable"],
      [429, "OVERLOADED", "retryable"],
      [429, "LIMIT_EXCEEDED", "refused"],
      [500, "INTERNAL", "retryable"],
      [503, "SERVICE_UNAVAILABLE", "retryable"]
    ];
    for (const [status, code, kind] of cases) expect(daytonaErrorKind(status, code), code).toBe(kind);
  });

  it("links to where the person sorts it out", async () => {
    const s = service();
    for (const [status, code, page] of [
      [402, "ORG_SUSPENDED", "billing/wallet"],
      [402, "PROJECT_BUDGET_EXCEEDED", "spending"],
      [429, "LIMIT_EXCEEDED", "limits"]
    ] as const) {
      s.api.intercept = () => daytonaFailure(status, code, "Daytona’s words");
      await expect(s.provider.create(REQUEST)).rejects.toMatchObject({
        kind: "refused",
        message: "Daytona’s words",
        billingUrl: `https://app.daytona.com/dashboard/${page}`
      });
    }
  });

  it("names the permission a key lacks", async () => {
    const s = service();
    const id = await running(s);
    s.api.keys.get("dtn_ada")!.permissions = ["read:sandboxes"];
    await expect(s.provider.stop(id)).rejects.toMatchObject({ kind: "refused", action: "stop", message: expect.stringContaining("write:sandboxes") });
    await expect(s.provider.delete(id)).rejects.toMatchObject({ kind: "refused", action: "delete", message: expect.stringContaining("delete:sandboxes") });
    s.api.keys.get("dtn_ada")!.permissions = [];
    await expect(s.provider.get(id)).rejects.toMatchObject({ kind: "refused", message: expect.stringContaining("read:sandboxes") });
  });

  it("never carries the key", async () => {
    const s = service();
    const id = await running(s);
    for (const answer of [
      () => new Response("<html>", { status: 200 }),
      () => new Response("bad gateway", { status: 502 }),
      () => {
        throw new Error("Bearer dtn_ada");
      }
    ]) {
      s.api.intercept = answer;
      const error = (await s.provider.get(id).catch((e: unknown) => e)) as Error;
      expect(error).toMatchObject({ name: "SandboxError", kind: "retryable" });
      expect(`${error.message} ${JSON.stringify(error)}`).not.toContain("dtn_ada");
    }
  });
});

describe("Daytona accounts", () => {
  const verify = (api: FakeDaytona, apiKey = "dtn") => new DaytonaProvider({ apiKey, fetch: api.fetch }).account();

  it("reads whose key it is, asking only for what the key may read", async () => {
    const api = new FakeDaytona().key("dtn", "Ada", "Default");
    expect(await verify(api)).toEqual({ accountKey: "Ada-id/Default-id", account: "Ada (Default)", capabilities: daytona.capabilities });
    expect(asked(api)).toEqual(["GET /api-keys/current"]);
  });

  it("offers what the organization’s limits leave room for", async () => {
    const api = new FakeDaytona().key("dtn", "Ada", "Default", [...ALL, "read:limits"]);
    api.limits = { sandbox_timeout: { max_seconds: 172_800 }, sandbox_resources: { max_cores: 4, max_memory_mib: 8192 } };
    const { capabilities } = await verify(api);
    expect(capabilities).toMatchObject({ ttlRequired: true, maxTtlSeconds: 172_800 });
    expect(capabilities.sizes).toEqual(DAYTONA_SIZES.slice(0, 2));
    expect(capabilities.sizes[0]).toEqual({ id: "small", vcpu: 2, memoryGb: 4, price: "Up to $0.12 an hour" });
    // Never less than it can cost.
    expect(DAYTONA_SIZES.map((s) => s.price)).toEqual(["Up to $0.12 an hour", "Up to $0.24 an hour", "Up to $0.47 an hour", "Up to $0.93 an hour"]);
    expect(daytona.info.costNote).toMatch(/regions cost more/);
  });

  it("says when the project’s budget is used up", async () => {
    const api = new FakeDaytona().key("dtn", "Ada", "Default", [...ALL, "read:spending"]);
    expect((await verify(api)).problem).toBeUndefined();
    api.budgetExceededAt = "2026-12-20T00:00:00Z";
    expect((await verify(api)).problem).toEqual({
      message: "This Daytona project has reached its monthly budget.",
      billingUrl: "https://app.daytona.com/dashboard/spending"
    });
  });

  it("refuses a dead key, and one that lacks a permission by its name", async () => {
    const api = new FakeDaytona().key("dtn", "Ada", "Default", ["write:sandboxes"]);
    await expect(verify(api, "nonsense")).rejects.toMatchObject({ kind: "auth" });
    await expect(verify(api)).rejects.toMatchObject({
      kind: "refused",
      message: "That Daytona key lacks “read:sandboxes”, “delete:sandboxes”. Make one that has them."
    });
  });

  it("is offered for sandboxes only, with a key", () => {
    expect(daytona.info).toMatchObject({ uses: ["sandboxes"], connect: ["key"] });
  });
});
