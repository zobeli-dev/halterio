/** Freestyle (src/cloud/providers/freestyle.ts) over a fake of its API. */
import { describe, expect, it, vi } from "vitest";
import { FreestyleProvider, freestyleDomain, freestyleErrorKind, freestyleState } from "../../src/cloud/providers/freestyle";
import { SandboxError, type CreateSandbox } from "../../src/cloud/sandbox-provider";
import { FakeFreestyle, freestyleError } from "./freestyle-fake";

const REQUEST: CreateSandbox = {
  idempotencyKey: "cc-1-1",
  name: "halterio-cc-1-1",
  env: {},
  machine: "default",
  ttlSeconds: null,
  ports: [],
  labels: { halterio: "computer", "halterio-id": "cc-1" },
  base: true
};

const setup = () => {
  const api = new FakeFreestyle(["key_ada"]);
  const waits: number[] = [];
  const provider = new FreestyleProvider({ apiKey: "key_ada", fetch: api.fetch, wait: async (ms) => void waits.push(ms) });
  return { api, provider, waits, vm: () => api.only("key_ada") };
};

describe("a Freestyle VM's life", () => {
  it("is made from the image of its size, closed to the internet", async () => {
    const { api, provider } = setup();
    const created = await provider.create(REQUEST);
    expect(created).toEqual({ retentionDays: null, sandboxId: "vm-0a1b2c3d-0000-4000-8000-000000000001", createdAt: Date.parse("2026-12-22T12:00:00Z") });
    expect(api.calls[0]!.headers.get("authorization")).toBe("Bearer key_ada");
    expect(api.calls[0]!.body).toEqual({
      slug: "halterio-cc-1-1",
      displayName: "halterio-cc-1-1",
      snapshotId: "freestyle/ubuntu",
      metadata: { halterio: "computer", "halterio-id": "cc-1" },
      automaticRestart: true,
      firewall: { rules: [{ action: "allow", source: {}, destination: { public: true } }] }
    });
    expect((await provider.get(created.sandboxId)).state).toBe("ready");
  });

  it("a create whose answer was lost finds the machine it made", async () => {
    const { api, provider } = setup();
    const lost = new FreestyleProvider({
      apiKey: "key_ada",
      fetch: async (url, init) => {
        await api.fetch(url, init);
        throw new TypeError("connection reset");
      }
    });
    await expect(lost.create(REQUEST)).rejects.toMatchObject({ kind: "retryable" });
    expect((await provider.create(REQUEST)).sandboxId).toBe(api.only("key_ada").id);
    expect(api.accounts.get("key_ada")!.vms.size).toBe(1);
  });

  it("tells a taken name from no room, and never takes over another VM", async () => {
    const { api, provider, vm } = setup();
    api.before = (call) => (call.method === "POST" ? freestyleError(409, "CONFLICT", "No capacity is available") : undefined);
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "retryable", message: "No capacity is available" });
    api.before = () => undefined;
    await provider.create(REQUEST);
    vm().metadata = {};
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "conflict" });
  });

  it("powers off, stays off whatever knocks, and comes back at the same address", async () => {
    const { api, provider, vm } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    const link = await provider.hostPort(sandboxId, 28655);
    expect(link).toBe("https://hlt-0a1b2c3d000040008000000000000001-28655.style.dev");
    expect(await provider.hostPort(sandboxId, 28655)).toBe(link);
    expect(api.calls.filter((call) => call.method === "POST" && call.path === "/tls").map((call) => call.body)).toEqual([
      {
        action: "allow",
        domain: "hlt-0a1b2c3d000040008000000000000001-28655.style.dev",
        protocol: "http",
        source: { public: true },
        destination: { vmId: sandboxId, port: 28655 },
        description: "Opened by Halterio"
      }
    ]);

    await provider.stop(sandboxId);
    expect(vm().state).toBe("stopped");
    expect(api.visit(link)).toBe(false);
    expect((await provider.get(sandboxId)).state).toBe("stopped");
    // Late, from before the stop: it must not let traffic in again.
    await provider.extendTtl(sandboxId, 3600);
    expect(api.visit(link)).toBe(false);

    await provider.resume(sandboxId, { ttlSeconds: null });
    expect(vm()).toMatchObject({ state: "running", boots: 2, maxRunTotalSeconds: null });
    expect(api.visit(link)).toBe(true);
    expect(await provider.hostPort(sandboxId, 28655)).toBe(link);
  });

  it("pauses a machine that won't power off", async () => {
    const { api, provider, vm, waits } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.hangs = true;
    await provider.stop(sandboxId);
    expect(vm()).toMatchObject({ state: "paused", maxRunTotalSeconds: 1 });
    // Within one try of a stop step (2 minutes).
    expect(waits.reduce((a, b) => a + b, 0)).toBeLessThan(60_000);
  });

  it("a stop that finds it stopped still keeps traffic out", async () => {
    const { api, provider, vm } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    vm().state = "stopped";
    await provider.stop(sandboxId);
    expect(vm().maxRunTotalSeconds).toBe(1);
    const before = api.calls.length;
    await provider.stop(sandboxId);
    expect(api.calls.length).toBe(before + 1);
  });

  it("a stopped machine counts as stopped when traffic can't be kept out", async () => {
    const { api, provider, vm } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    const warned = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    api.before = (call) => (call.method === "PATCH" ? freestyleError(500, "INTERNAL_ERROR") : undefined);
    await provider.stop(sandboxId);
    expect(vm().state).toBe("stopped");
    expect(warned).toHaveBeenCalledOnce();
    warned.mockRestore();
  });

  it("runs only so long when it was given a time", async () => {
    const { provider, vm } = setup();
    const { sandboxId } = await provider.create({ ...REQUEST, ttlSeconds: 7200 });
    expect(vm().maxRunTotalSeconds).toBe(7200);
    vm().totalRunSeconds = 5000;
    await provider.extendTtl(sandboxId, 7200);
    expect(vm().maxRunTotalSeconds).toBe(12_200);
    await provider.stop(sandboxId);
    await provider.resume(sandboxId, { ttlSeconds: 3600 });
    expect(vm()).toMatchObject({ state: "running", maxRunTotalSeconds: 8600 });
  });

  it("grows on resume, never shrinks, and leaves the disk alone", async () => {
    const { api, provider, vm } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    await provider.stop(sandboxId);
    await provider.resume(sandboxId, { ttlSeconds: null, machine: "large" });
    expect(vm().resources).toEqual({ cpu: 8, memory: 16_384, storage: 32_768 });
    await provider.stop(sandboxId);
    await provider.resume(sandboxId, { ttlSeconds: null, machine: "small" });
    expect(vm().resources.cpu).toBe(8);
    expect(api.calls.filter((call) => call.path.endsWith("/resize"))).toHaveLength(1);
  });

  it("one that can't start stays off, and says why", async () => {
    const { api, provider, vm } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    const link = await provider.hostPort(sandboxId, 28655);
    await provider.stop(sandboxId);
    api.before = (call) => (call.path.endsWith("/start") ? freestyleError(429, "LIMIT_EXCEEDED", "Your plan runs 10 VMs at once") : undefined);
    await expect(provider.resume(sandboxId, { ttlSeconds: null })).rejects.toMatchObject({
      kind: "refused",
      message: "Your plan runs 10 VMs at once",
      billingUrl: "https://dash.freestyle.sh/billing"
    });
    expect(api.visit(link)).toBe(false);
    api.before = (call) => (call.path.endsWith("/start") ? freestyleError(409, "CONFLICT", "No capacity is available") : undefined);
    await expect(provider.resume(sandboxId, { ttlSeconds: null })).rejects.toMatchObject({ kind: "retryable" });
    // Traffic was faster than the start.
    vm().state = "running";
    await expect(provider.resume(sandboxId, { ttlSeconds: null })).resolves.toBeUndefined();
  });

  it("maps every state", () => {
    expect(["starting", "running", "pausing", "paused", "stopped", "new"].map(freestyleState)).toEqual([
      "provisioning",
      "ready",
      "stopping",
      "stopped",
      "stopped",
      "provisioning"
    ]);
  });
});

describe("commands", () => {
  it("report the real exit code, and a timeout as one", async () => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.run = () => ({ statusCode: 3, stdout: "a", stderr: "b" });
    expect(await provider.exec(sandboxId, { command: "make", timeoutSeconds: 10 })).toEqual({ exitCode: 3, stdout: "a", stderr: "b", timedOut: false });
    api.run = () => ({ stdout: "half" });
    expect(await provider.exec(sandboxId, { command: "make", timeoutSeconds: 10 })).toEqual({ exitCode: null, stdout: "half", stderr: "", timedOut: true });
  });

  it("wait for a long one in the background", async () => {
    const { api, provider, waits } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.pending = 3;
    api.run = () => ({ statusCode: 0, stdout: "installed" });
    expect((await provider.exec(sandboxId, { command: "install", timeoutSeconds: 600 })).stdout).toBe("installed");
    expect(waits).toHaveLength(3);
    const call = api.calls.find((c) => c.path.endsWith("/exec-await"))!;
    expect(call.body).toEqual({ command: "install", timeoutMs: 600_000 });
  });

  it("are asked again when their answer expired: the machine is still there", async () => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.pending = 1;
    api.before = (call) => (call.path.startsWith("/background-requests/") ? freestyleError(404, "NOT_FOUND") : undefined);
    await expect(provider.exec(sandboxId, { command: "x", timeoutSeconds: 600 })).rejects.toMatchObject({ kind: "retryable" });
  });
});

describe("what Freestyle refuses", () => {
  it.each([
    [401, "INVALID_API_KEY", "auth"],
    [401, "KEY_RESOLVER_UNAVAILABLE", "retryable"],
    [402, "PAYMENT_REQUIRED", "refused"],
    [403, "FORBIDDEN", "refused"],
    [404, "NOT_FOUND", "notFound"],
    [409, "CONFLICT", "conflict"],
    [409, "VM_NON_RESPONSIVE", "retryable"],
    [429, "RATE_LIMITED", "retryable"],
    [429, "LIMIT_EXCEEDED", "refused"],
    [400, "BAD_REQUEST", "fatal"],
    [500, "INTERNAL_ERROR", "retryable"],
    [503, "FILE_RESOURCE_BUSY", "retryable"]
  ] as const)("%i %s is %s", (status, code, kind) => {
    expect(freestyleErrorKind(status, code)).toBe(kind);
  });

  it("says it in Freestyle's words, with where to pay", async () => {
    const { api, provider } = setup();
    const refusal = async (answer: Response) => {
      api.before = () => answer;
      const error = await provider.create(REQUEST).catch((e: unknown) => e);
      expect(error).toBeInstanceOf(SandboxError);
      expect((error as Error).message).not.toContain("key_ada");
      return error as SandboxError;
    };
    expect(await refusal(freestyleError(429, "LIMIT_EXCEEDED", "VMs on your plan have at most 4 vCPU"))).toMatchObject({
      kind: "refused",
      message: "VMs on your plan have at most 4 vCPU",
      billingUrl: "https://dash.freestyle.sh/billing"
    });
    expect((await refusal(freestyleError(429, "RATE_LIMITED", "Slow down", { "retry-after": "5" }))).kind).toBe("retryable");
    expect((await refusal(freestyleError(429, "RATE_LIMITED", "Slow down", { "retry-after": "86400" }))).kind).toBe("refused");
    expect(await refusal(freestyleError(403, "FORBIDDEN"))).toMatchObject({ kind: "refused", action: "create", billingUrl: undefined });
    expect(await refusal(new Response("<html>", { status: 502 }))).toMatchObject({ kind: "retryable", message: "Freestyle answered 502." });
  });

  it("a full list of addresses is the account's limit", async () => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.before = (call) => (call.path === "/tls" ? freestyleError(409, "CONFLICT", "Your account is at its TLS rule limit") : undefined);
    await expect(provider.hostPort(sandboxId, 3000)).rejects.toMatchObject({ kind: "refused", message: "Your account is at its TLS rule limit" });
  });

  it("a key that stops working during a stop is said", async () => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.before = (call) => (call.path.endsWith("/exec-await") ? freestyleError(401, "INVALID_API_KEY") : undefined);
    await expect(provider.stop(sandboxId)).rejects.toMatchObject({ kind: "auth" });
  });
});

it("says how long each stopped machine is kept, as its plan has it", async () => {
  const { api, provider } = setup();
  api.reclaimsAfter = 10.5 * 86_400;
  const created = await provider.create(REQUEST);
  expect(created.retentionDays).toBe(10);
  expect((await provider.get(created.sandboxId)).retentionDays).toBe(10);
  // The person paid for more: it isn't deleted any more.
  delete api.only("key_ada").autoDeleteSeconds;
  expect((await provider.get(created.sandboxId)).retentionDays).toBeNull();
});

it("gives every port of every machine a name of its own", () => {
  const id = "vm-0a1b2c3d-0000-4000-8000-000000000001";
  const names = [freestyleDomain(id, 3000), freestyleDomain(id, 65_535), freestyleDomain(id.replace(/1$/, "2"), 3000)];
  expect(new Set(names).size).toBe(3);
  for (const name of names) expect(name.split(".")[0]!.length).toBeLessThanOrEqual(63);
});

it("checks a key without looking at the person's machines", async () => {
  const { api, provider } = setup();
  expect(await provider.account()).toEqual({ account: "Freestyle account", capabilities: expect.anything() });
  expect(api.calls.map((call) => `${call.method} ${call.path}`)).toEqual(["GET /vms?limit=1&metadata=halterio%3Acomputer"]);
  await expect(new FreestyleProvider({ apiKey: "nonsense", fetch: api.fetch }).account()).rejects.toMatchObject({ kind: "auth" });
});
