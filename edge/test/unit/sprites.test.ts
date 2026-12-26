/** Fly.io Sprites (src/cloud/providers/sprites.ts) over a fake of its API. */
import { describe, expect, it, vi } from "vitest";
import { SPRITES_SIZES, SpritesProvider, spriteName, sprites, spritesErrorKind, spritesState } from "../../src/cloud/providers/sprites";
import { SandboxError, type CreateSandbox } from "../../src/cloud/sandbox-provider";
import { FakeSprites, spritesError } from "./sprites-fake";

const REQUEST: CreateSandbox = {
  idempotencyKey: "cc-00000000-0000-0000-0000-000000000000-1",
  name: "halterio-cc-00000000-0000-0000-0000-000000000000-1",
  env: {},
  machine: "default",
  ttlSeconds: null,
  ports: [],
  labels: { halterio: "computer", "halterio-id": "cc-00000000-0000-0000-0000-000000000000" },
  base: true
};

const setup = () => {
  const api = new FakeSprites({ fm2_ada: "ada-org" });
  const provider = new SpritesProvider({ token: "fm2_ada", fetch: api.fetch });
  return { api, provider, sprite: () => api.only("ada-org") };
};

const words = (body: unknown, status: number, headers: Record<string, string> = {}) =>
  new Response(JSON.stringify(body), { status, headers });

describe("a Sprite's life", () => {
  it("is made with its size, awake until stopped, and with Direct Link's address public", async () => {
    const { api, provider } = setup();
    const { sandboxId, createdAt } = await provider.create(REQUEST);
    const name = await spriteName(REQUEST.idempotencyKey);
    expect(sandboxId).toBe(`${name}.sprite-00000001`);
    expect(createdAt).toBe(1_766_400_000_000);
    expect(api.calls[0]!.headers.get("authorization")).toBe("Bearer fm2_ada");
    expect(api.calls[0]!.body).toEqual({
      name,
      labels: ["halterio=computer", "halterio-id=cc-00000000-0000-0000-0000-000000000000"],
      config: { max_cpus: 4, max_ram_gb: 8, auto_idle: false },
      services: { http: { endpoint: { port: 28655, protocol: "http" } } },
      url_settings: { auth: "public" },
      start: true
    });
    const link = await provider.hostPort(sandboxId, 28655);
    expect(link).toBe(`https://${name}-ada9z.sprites.app`);
    expect(api.visit(`${link}/`)).toBe(true);
  });

  it("a create whose answer was lost finds the machine it made", async () => {
    const { api, provider } = setup();
    const lost = new SpritesProvider({
      token: "fm2_ada",
      fetch: async (url, init) => {
        await api.fetch(url, init);
        throw new TypeError("connection reset");
      }
    });
    await expect(lost.create(REQUEST)).rejects.toMatchObject({ kind: "retryable" });
    const { sandboxId } = await provider.create(REQUEST);
    expect(api.orgs.get("ada-org")!.size).toBe(1);
    expect((await provider.get(sandboxId)).state).toBe("ready");
  });

  it("starts the machine an earlier try made and didn't start", async () => {
    for (const status of ["cold", "warm", "suspended", "error"] as const) {
      const { api, provider, sprite } = setup();
      const { sandboxId } = await provider.create(REQUEST);
      sprite().status = status;
      expect((await provider.create(REQUEST)).sandboxId).toBe(sandboxId);
      expect((await provider.get(sandboxId)).state, status).toBe("ready");
      expect(api.calls.filter((c) => c.path.endsWith("/start"))).toHaveLength(1);
    }
  });

  it("never takes over a Sprite that isn't Halterio's", async () => {
    const { provider, sprite } = setup();
    await provider.create(REQUEST);
    sprite().labels = ["mine"];
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "conflict" });
  });

  it("nothing on the internet wakes a stopped one, and its addresses come back", async () => {
    const { api, provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    const link = `${await provider.hostPort(sandboxId, 28655)}/`;
    const web = await provider.hostPort(sandboxId, 3000);
    expect(web).toMatch(/^https:\/\/p3000--halterio-[0-9a-f]{12}--default--ada-org\.sprites\.app$/);
    expect([api.visit(link), api.visit(web)]).toEqual([true, true]);

    await provider.stop(sandboxId);
    expect([api.visit(link), api.visit(web)]).toEqual([false, false]);
    expect((await provider.get(sandboxId)).state).toBe("stopped");
    expect(sprite().status).toBe("cold");

    await provider.resume(sandboxId, { ttlSeconds: null });
    expect((await provider.get(sandboxId)).state).toBe("ready");
    expect(sprite().boots).toBe(2);
    expect([api.visit(link), api.visit(web)]).toEqual([true, true]);
    expect(await provider.hostPort(sandboxId, 3000)).toBe(web);
  });

  it("leaves services the person made as they are", async () => {
    const { provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    sprite().services.dashboard = { endpoint: { port: 9000, protocol: "http" } };
    sprite().serviceAuth.dashboard = { auth: "public" };
    await provider.stop(sandboxId);
    expect(sprite().serviceAuth.dashboard).toEqual({ auth: "public" });
  });

  it("opens the address of one that was started at Fly.io", async () => {
    const { provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    await provider.stop(sandboxId);
    sprite().status = "running";
    expect((await provider.get(sandboxId)).state).toBe("ready");
    expect(sprite().auth).toBe("public");
  });

  it("a look at it during a stop doesn't leave the address open", async () => {
    const { api, provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.before = (call) => {
      if (call.path.endsWith("/stop")) sprite().auth = "public";
      return undefined;
    };
    await provider.stop(sandboxId);
    expect(sprite()).toMatchObject({ status: "cold", auth: "sprite" });
  });

  it("one that couldn't start stays closed", async () => {
    const { api, provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    await provider.stop(sandboxId);
    api.before = (call) => (call.path.endsWith("/start") ? words({ type: "error", error: { code: "sprite_spend_limit_reached", message: "Spend limit reached" } }, 403) : undefined);
    await expect(provider.resume(sandboxId, { ttlSeconds: null })).rejects.toMatchObject({
      kind: "refused",
      message: "Spend limit reached",
      billingUrl: "https://fly.io/dashboard/personal/billing"
    });
    expect(sprite().auth).toBe("sprite");
  });

  it("comes back as another size, and a second resume is harmless", async () => {
    const { provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    await provider.stop(sandboxId);
    await provider.resume(sandboxId, { ttlSeconds: null, machine: "large" });
    await provider.resume(sandboxId, { ttlSeconds: null, machine: "large" });
    expect(sprite().booted).toMatchObject({ max_cpus: 8, max_ram_gb: 16 });
    expect(sprite().boots).toBe(2);
  });

  it("stops by itself only when it was given a time", async () => {
    const { provider, sprite } = setup();
    const { sandboxId } = await provider.create({ ...REQUEST, ttlSeconds: 7200 });
    expect(sprite().config).toMatchObject({ auto_idle: "warm", idle_timeout_ms: 7_200_000 });
    await provider.extendTtl(sandboxId, 21_600);
    expect(sprite().booted).toMatchObject({ auto_idle: "warm", idle_timeout_ms: 21_600_000 });
    await provider.extendTtl(sandboxId, null);
    expect(sprite().booted.auto_idle).toBe(false);
  });

  it("is gone as soon as Fly.io is deleting it, whoever has the name next", async () => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    await provider.delete(sandboxId);
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "retryable", providerCode: "name_being_deleted" });
    expect((await provider.get(sandboxId)).state).toBe("deleted");
    const again = await provider.create(REQUEST);
    expect(again.sandboxId).not.toBe(sandboxId);
    expect((await provider.get(sandboxId)).state).toBe("deleted");
    await expect(provider.delete(sandboxId)).rejects.toMatchObject({ kind: "notFound" });
    expect(api.orgs.get("ada-org")!.size).toBe(1);
  });

  it("doesn't keep a machine of the older kind", async () => {
    const { api, provider, sprite } = setup();
    api.backend = "sprites_1";
    await expect(provider.create(REQUEST)).rejects.toMatchObject({ kind: "refused", message: expect.stringContaining("turn on Sprites 2") });
    expect(sprite().status).toBe("deleting");
  });

  it("maps warm to stopped, and says why one is broken", async () => {
    expect(["running", "warm", "suspended", "cold", "deleting", "error", "new"].map(spritesState)).toEqual([
      "ready",
      "stopped",
      "stopped",
      "stopped",
      "deleted",
      "error",
      "provisioning"
    ]);
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    const [name, id] = sandboxId.split(".");
    api.before = () => words({ id, name, status: "error", last_error: "system_init_failed", last_error_message: "systemd exited\nwhile booting" }, 200);
    expect(await provider.get(sandboxId)).toEqual({ state: "error", error: "systemd exited while booting" });
  });
});

describe("commands", () => {
  const exec = async (lines: unknown[]) => {
    const { api, provider } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    api.run = () => lines;
    return { api, result: provider.exec(sandboxId, { command: "make", timeoutSeconds: 600 }) };
  };

  it("report the real exit code", async () => {
    const { api, result } = await exec([
      { type: "stdout", data: "a" },
      { type: "exec", exit_status: 3, stdout: "a", stderr: "b", truncated: false }
    ]);
    expect(await result).toEqual({ exitCode: 3, stdout: "a", stderr: "b", timedOut: false });
    expect(api.calls.at(-1)!.body).toEqual({ command: "make", timeout_ms: 600_000, stream: true });
  });

  it("keep what one that ran too long had said", async () => {
    const { result } = await exec([
      { type: "stdout", data: "one " },
      { type: "stderr", data: "oops" },
      { type: "stdout", data: "two" },
      { type: "error", error: { code: "exec_timeout", message: "timed out" } }
    ]);
    expect(await result).toEqual({ exitCode: null, stdout: "one two", stderr: "oops", timedOut: true });
  });

  it("take all the output when the last line was cut", async () => {
    const { result } = await exec([
      { type: "stdout", data: "lots of it" },
      { type: "exec", exit_status: 0, stdout: "lots", stderr: "", truncated: true }
    ]);
    expect((await result).stdout).toBe("lots of it");
  });

  it("are asked again when the stream was lost", async () => {
    await expect((await exec([{ type: "error", error: { code: "exec_stream_lost", message: "lost" } }])).result).rejects.toMatchObject({ kind: "retryable" });
    await expect((await exec([{ type: "stdout", data: "half" }])).result).rejects.toMatchObject({ kind: "retryable" });
  });
});

describe("what Fly.io refuses", () => {
  it.each([
    [401, "authentication_failed", "auth"],
    [402, "free_plan_limit", "refused"],
    [403, "forbidden", "refused"],
    [409, "compute_provider_not_enabled", "refused"],
    [404, "not_found", "notFound"],
    [409, "already_running", "conflict"],
    [409, "name_being_deleted", "retryable"],
    [429, "rate_limited", "retryable"],
    [429, "org_limit_exceeded", "retryable"],
    [500, "http_500", "retryable"],
    [503, "storage_busy", "retryable"],
    [0, "sprite_start_failed", "retryable"],
    [0, "sprite_spend_limit_reached", "refused"],
    [0, "unauthorized", "auth"],
    [422, "system_init_failed", "fatal"],
    [400, "timeout_ms_too_large", "fatal"]
  ] as const)("%i %s is %s", (status, code, kind) => {
    expect(spritesErrorKind(status, code)).toBe(kind);
  });

  const refusedWith = async (answer: Response) => {
    const { api, provider } = setup();
    api.before = () => answer;
    const error = await provider.create(REQUEST).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SandboxError);
    expect((error as Error).message).not.toContain("fm2_");
    return error as SandboxError;
  };

  it("sends someone to pay where Fly.io says", async () => {
    const problem = { type: "about:blank", title: "Limit", status: 402, code: "free_plan_limit", detail: "The Free plan has 3 Sprites.", error: "x", message: "y", retryable: false };
    expect(await refusedWith(words({ ...problem, resolve_url: "https://fly.io/dashboard/ada-org/billing" }, 402))).toMatchObject({
      kind: "refused",
      message: "The Free plan has 3 Sprites.",
      billingUrl: "https://fly.io/dashboard/ada-org/billing"
    });
    expect((await refusedWith(words({ ...problem, resolve_url: "https://evil.example/pay" }, 402))).billingUrl).toBe("https://fly.io/dashboard/personal/billing");
  });

  it("retries a limit that clears soon, and shows one that doesn't", async () => {
    const limit = (seconds: string) => words({ error: "Too many running Sprites.", code: "org_limit_exceeded", upgrade_url: "https://fly.io/plans" }, 429, { "retry-after": seconds });
    expect((await refusedWith(limit("30"))).kind).toBe("retryable");
    expect(await refusedWith(limit("7200"))).toMatchObject({ kind: "refused", billingUrl: "https://fly.io/plans" });
  });

  it("names what the token may not do", async () => {
    expect(await refusedWith(words({ error: "token does not allow this request: resource_unspecified" }, 403))).toMatchObject({
      kind: "refused",
      action: "create",
      message: expect.stringContaining("resource_unspecified")
    });
  });

  it("reads every shape an error comes in", async () => {
    expect((await refusedWith(words({ errors: { name: ["is invalid"] } }, 400))).message).toMatch(/name.*is invalid/);
    expect((await refusedWith(words({ error: "sprite_creation_rate_limited", message: "Slow down" }, 429))).message).toBe("Slow down");
    expect(await refusedWith(new Response("<html>Bad gateway</html>", { status: 502 }))).toMatchObject({ kind: "retryable", message: "Fly.io answered 502." });
  });

  it("a machine that can't be opened is still up; a rejected token is still said", async () => {
    const { api, provider, sprite } = setup();
    const { sandboxId } = await provider.create(REQUEST);
    sprite().auth = "sprite";
    const warned = vi.spyOn(console, "warn").mockImplementation(() => undefined);
    api.before = (call) => (call.method === "PUT" ? spritesError(503, "storage_busy") : undefined);
    expect((await provider.get(sandboxId)).state).toBe("ready");
    expect(warned).toHaveBeenCalledOnce();
    warned.mockRestore();
    api.before = (call) => (call.method === "PUT" ? words({ error: "token expired" }, 401) : undefined);
    await expect(provider.get(sandboxId)).rejects.toMatchObject({ kind: "auth" });
  });

  it("says when another port's address would be too long", async () => {
    const org = "an-organization-with-a-long-name";
    const api = new FakeSprites({ fm2_ada: org });
    const provider = new SpritesProvider({ token: "fm2_ada", fetch: api.fetch });
    const { sandboxId } = await provider.create(REQUEST);
    await expect(provider.hostPort(sandboxId, 3000)).rejects.toMatchObject({ kind: "refused", providerCode: "address_too_long" });
    expect(await provider.hostPort(sandboxId, 28655)).toMatch(/^https:/);
  });
});

describe("checking a token", () => {
  it("says whose it is without looking at the person's Sprites", async () => {
    const { api, provider } = setup();
    expect(await provider.account()).toEqual({ accountKey: "ada-org", account: "ada-org", capabilities: expect.objectContaining({ sizes: SPRITES_SIZES }) });
    expect(api.calls.map((call) => `${call.method} ${call.path}`)).toEqual(["GET /sprites?prefix=halterio-&max_results=1", "GET /tokens/self"]);
  });

  it("tells a wrong token from one that may only read", async () => {
    const { api, provider } = setup();
    await expect(new SpritesProvider({ token: "nonsense", fetch: api.fetch }).account()).rejects.toMatchObject({ kind: "auth" });
    api.before = (call) => (call.path === "/tokens/self" ? words({ format: "opaque", id: "t", max_child_ttl: 0, privileges: ["usage.read"] }, 200) : undefined);
    await expect(provider.account()).rejects.toMatchObject({ kind: "refused", action: "create" });
  });

  it("refuses a token narrowed to some Sprites or actions, and takes one that only expires", async () => {
    const { api, provider } = setup();
    let self: Record<string, unknown> = {};
    api.before = (call) => (call.path === "/tokens/self" ? words({ format: "macaroon", id: "t", max_child_ttl: 0, ...self }, 200) : undefined);
    const validity = { type: "ValidityWindow", body: { not_before: 1, not_after: 2_000_000_000 } };
    for (const caveat of [
      { type: "Sprites", body: { sprites: { "*": ["read", "exec"] } } },
      { type: "NamePrefix", body: { prefix: "agent-7-" } },
      { type: "CreateLimits", body: { max_sprites: 5 } },
      { type: "Whatever", body: null },
      { type: "IfPresent", body: { ifs: [{ type: "Sprites", body: { sprites: { web: ["read"] } } }], else: 0 } }
    ]) {
      self = { caveats: [validity, caveat] };
      await expect(provider.account(), caveat.type).rejects.toMatchObject({ kind: "refused", message: expect.stringMatching(/Make one on your organization’s/) });
    }
    self = { policy: { name_prefix: "agent-" } };
    await expect(provider.account()).rejects.toMatchObject({ kind: "refused" });
    for (self of [{ caveats: [validity], expires_at: "2033-05-18T03:33:20Z" }, { policy: { expires_at: "2033-05-18T03:33:20Z", name_prefix: null } }, { caveats: [] }]) {
      expect((await provider.account()).accountKey).toBe("ada-org");
    }
  });

  it("never prices an hour below what it can cost", () => {
    for (const { vcpu, memoryGb, price } of SPRITES_SIZES) {
      expect(Number(/\$([\d.]+)/.exec(price!)![1])).toBeGreaterThanOrEqual(vcpu * 0.0385 + memoryGb * 0.021875 - 1e-9);
    }
    expect(sprites.info.costNote).toMatch(/storage/);
  });
});
