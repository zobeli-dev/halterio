import { describe, expect, it } from "vitest";
import { SandboxError, classifyFailure, sandboxUserMessage, type CreateSandbox } from "../sandbox-provider";
import { BOAT_CAPABILITIES, BOAT_SCREEN_TTL_MS, BoatProvider, boatCapabilities, boatErrorKind, boatScreenUrl, boatState, type BoatConfig } from "./boat";
import { BOAT_BROWSER_STREAM_REPAIR_SCRIPT, BOAT_BROWSER_STREAM_REPAIR_TIMEOUT_S } from "./boat-browser-stream";
import { BOAT_OPEN_LINK_NOT_RUNNING, BOAT_OPEN_LINK_SCRIPT } from "./boat-open-link";

type Call = { url: string; init: RequestInit };

/** The provider over a function that answers for Boat, and what it asked. */
const fakeBoat = (reply: (call: Call) => Response, config: Partial<BoatConfig> = {}) => {
  const calls: Call[] = [];
  const boat = new BoatProvider({
    apiKey: "k",
    base: "https://boat.test/api/v1/",
    ...config,
    fetch: async (url, init) => {
      const call = { url, init: init ?? {} };
      calls.push(call);
      return reply(call);
    }
  });
  return { boat, calls };
};

const jsonReply = (status: number, body: unknown) =>
  new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });

const boatErr = (status: number, code: string, extra: Record<string, unknown> = {}) =>
  jsonReply(status, { ok: false, type: "sandbox.error", status, code, message: `${code} happened`, ...extra });

const bodyOf = (call: Call) => JSON.parse(call.init.body as string) as Record<string, unknown>;
const pathOf = (call: Call) => new URL(call.url).pathname.replace("/api/v1", "");

const REQUEST: CreateSandbox = {
  idempotencyKey: "cc-x-1",
  name: "halterio-cc-x-1",
  env: { A: "1" },
  machine: "default",
  ttlSeconds: 7200,
  ports: [],
  labels: { halterio: "computer", "halterio-id": "cc-x" },
  base: true
};

describe("Boat provider wire format", () => {
  it("creates noEnv with the idempotency key and maps machine → type", async () => {
    const { boat, calls } = fakeBoat(() =>
      jsonReply(202, {
        ok: true,
        type: "sandbox.created",
        status: "provisioning",
        sandbox: { id: "bx_23456789", state: "provisioning", createdAt: "2026-10-01T12:00:00Z" }
      })
    );
    const created = await boat.create(REQUEST);
    expect(created).toEqual({ sandboxId: "bx_23456789", createdAt: Date.parse("2026-10-01T12:00:00Z") });
    expect(calls[0]!.url).toBe("https://boat.test/api/v1/sandboxes");
    const headers = new Headers(calls[0]!.init.headers);
    expect(headers.get("idempotency-key")).toBe("cc-x-1");
    expect(headers.get("authorization")).toBe("Bearer k");
    // The bearer must not follow a redirect.
    expect(calls[0]!.init.redirect).toBe("manual");
    expect(bodyOf(calls[0]!)).toEqual({
      type: "default",
      ttlSeconds: 7200,
      noEnv: true,
      env: { A: "1" },
      labels: { halterio: "computer", "halterio-id": "cc-x" },
      name: "halterio-cc-x-1",
      // In an organization every member could open it otherwise.
      visibility: "private"
    });
  });

  it("passes the person's Boat environment only when asked to", async () => {
    const { boat, calls } = fakeBoat(() => jsonReply(202, { ok: true, sandbox: { id: "bx_1", state: "provisioning" } }));
    await boat.create({ ...REQUEST, signIns: true });
    await boat.create({ ...REQUEST, signIns: false });
    expect(calls.map((c) => bodyOf(c).noEnv)).toEqual([false, true]);
    expect(bodyOf(calls[0]!)).toMatchObject({ visibility: "private" });
  });

  it("starts a machine with the person's sign-ins from the plain image", async () => {
    // The base image is built noEnv, and what is made from it stays so.
    const { boat, calls } = fakeBoat(() => jsonReply(202, { ok: true, sandbox: { id: "bx_1", state: "provisioning" } }), { baseShare: "bsh_1" });
    await boat.create({ ...REQUEST, signIns: true });
    await boat.create({ ...REQUEST, signIns: false });
    expect(calls.map((c) => [bodyOf(c).noEnv, bodyOf(c).from])).toEqual([
      [false, undefined],
      [true, "bsh_1"]
    ]);
  });

  it("starts from the base image's share code, and from the plain image when Boat refuses it", async () => {
    const made = () => jsonReply(202, { ok: true, sandbox: { id: "bx_1", state: "provisioning" } });
    const shared = fakeBoat(made, { baseShare: "bsh_1" });
    await shared.boat.create(REQUEST);
    await shared.boat.create({ ...REQUEST, base: false });
    expect(shared.calls.map((c) => bodyOf(c).from)).toEqual(["bsh_1", undefined]);

    for (const [status, code] of [
      [404, "not_found"],
      [410, "snapshot_data_expired"],
      [403, "snapshot_forbidden"],
      [400, "invalid_from"]
    ] as const) {
      const { boat, calls } = fakeBoat((call) => (bodyOf(call).from ? boatErr(status, code) : made()), { baseShare: "bsh_1" });
      expect((await boat.create(REQUEST)).sandboxId, code).toBe("bx_1");
      // Another body needs another key: the same one would conflict.
      expect(calls.map((c) => new Headers(c.init.headers).get("idempotency-key"))).toEqual(["cc-x-1", "cc-x-1-plain"]);
      expect(bodyOf(calls[1]!)).not.toHaveProperty("from");
    }

    // A no about the account, or a hiccup, is not about the image.
    for (const [status, code] of [
      [402, "billing_required"],
      [503, "out_of_capacity"]
    ] as const) {
      const { boat, calls } = fakeBoat(() => boatErr(status, code), { baseShare: "bsh_1" });
      await expect(boat.create(REQUEST)).rejects.toMatchObject({ providerCode: code });
      expect(calls).toHaveLength(1);
    }
  });

  it("deletes only with the confirm header and returns the operation id", async () => {
    const { boat, calls } = fakeBoat(() =>
      jsonReply(202, { ok: true, type: "sandbox.deleting", operation: { id: "bdop_1", status: "pending" } })
    );
    expect(await boat.delete("bx_23456789")).toEqual({ operationId: "bdop_1" });
    expect(calls[0]!.init.method).toBe("DELETE");
    expect(new Headers(calls[0]!.init.headers).get("x-ascii-confirm-delete")).toBe("bx_23456789");
  });

  it("asks for the desktop or the browser stream and hides Boat's overlay", async () => {
    const desktop = "https://box-node-1-desktop.on.boat.dev/stream.html?hostId=1&appId=2&theme=dark&width=1920&height=1080&fps=60#token=abc";
    const browser = "https://box-node-1-8190.on.boat.dev/stream.html?_token=p%2Bq&hostId=1&appId=2&theme=light#token=abc";
    const { boat, calls } = fakeBoat((call) =>
      call.url.includes("/desktop")
        ? jsonReply(200, { ok: true, type: "desktop.url", success: true, desktopUrl: desktop, viewerUrl: "https://boat.dev/dashboard/?desktop=1" })
        : jsonReply(200, { ok: true, success: true, browserUrl: browser })
    );
    const before = Date.now();
    const shown = await boat.screen("bx_1", { view: "desktop", theme: "dark" });
    expect(shown.url).toBe(
      "https://box-node-1-desktop.on.boat.dev/stream.html?hostId=1&appId=2&theme=dark&width=1920&height=1080&fps=60&overlay=0#token=abc"
    );
    expect(shown.expiresAt).toBeGreaterThanOrEqual(before + BOAT_SCREEN_TTL_MS);
    expect(calls[0]!.url).toBe("https://boat.test/api/v1/sandboxes/bx_1/desktop?theme=dark");
    expect(calls[0]!.init.method).toBe("POST");
    // What Boat signed is kept byte for byte: only the overlay switch is added.
    expect((await boat.screen("bx_1", { view: "browser", theme: "light" })).url).toBe(
      "https://box-node-1-8190.on.boat.dev/stream.html?_token=p%2Bq&hostId=1&appId=2&theme=light&overlay=0#token=abc"
    );
    // The browser view is asked for after the repair command (boat-browser-stream.ts).
    expect(calls.map((c) => new URL(c.url).pathname.split("/").pop())).toEqual(["desktop", "commands", "browser"]);
    expect(calls[2]!.url).toBe("https://boat.test/api/v1/sandboxes/bx_1/browser?theme=light");
  });

  it("repairs the browser stream's Sunshine before asking for the browser view, and never for the desktop", async () => {
    const browser = "https://box-node-1-8190.on.boat.dev/stream.html?_token=t&hostId=1&appId=2#token=abc";
    const { boat, calls } = fakeBoat((call) =>
      call.url.endsWith("/commands")
        ? jsonReply(200, { ok: true, exitCode: 0, stdout: "browser-stream ok unchanged\n", stderr: "" })
        : jsonReply(200, { ok: true, success: true, browserUrl: browser, desktopUrl: browser.replace("-8190", "-desktop") })
    );
    await boat.screen("bx_1", { view: "browser", theme: "dark" });
    expect(calls).toHaveLength(2);
    expect(calls[0]!.url).toBe("https://boat.test/api/v1/sandboxes/bx_1/commands");
    const sent = JSON.parse(calls[0]!.init.body as string) as { command: string; timeoutSeconds: number };
    expect(sent.timeoutSeconds).toBe(BOAT_BROWSER_STREAM_REPAIR_TIMEOUT_S);
    // The command carries the script whole, and always exits 0.
    const encoded = /printf %s '([A-Za-z0-9+/=]+)'/.exec(sent.command)?.[1];
    expect(atob(encoded ?? "")).toBe(BOAT_BROWSER_STREAM_REPAIR_SCRIPT);
    expect(sent.command.endsWith("exit 0; }")).toBe(true);

    calls.length = 0;
    await boat.screen("bx_1", { view: "desktop", theme: "dark" });
    expect(calls.map((c) => new URL(c.url).pathname.split("/").pop())).toEqual(["desktop"]);
  });

  it("a repair that fails or cannot run never stops the ask for the browser view", async () => {
    const browser = "https://box-node-1-8190.on.boat.dev/stream.html?_token=t&hostId=1&appId=2#token=abc";
    for (const repair of [() => boatErr(502, "command_failed"), () => jsonReply(200, { ok: true, exitCode: 1, stdout: "", stderr: "boom" })]) {
      const { boat } = fakeBoat((call) => (call.url.endsWith("/commands") ? repair() : jsonReply(200, { ok: true, success: true, browserUrl: browser })));
      expect((await boat.screen("bx_1", { view: "browser", theme: "dark" })).url).toContain("-8190.on.boat.dev/stream.html");
    }
    // The view's own failure still surfaces as before.
    const { boat: failing } = fakeBoat((call) => (call.url.endsWith("/commands") ? jsonReply(200, { ok: true, exitCode: 0 }) : boatErr(503, "browser_not_ready")));
    expect(((await failing.screen("bx_1", { view: "browser", theme: "dark" }).catch((e: unknown) => e)) as SandboxError).kind).toBe("retryable");
  });

  it("opens a link in the Cloud browser without letting a shell read it", async () => {
    let exitCode = 0;
    const { boat, calls } = fakeBoat(() => jsonReply(200, { ok: true, exitCode, stdout: "", stderr: "" }));
    const link = "http://localhost:5173/a?b='$(id)'&c=é";
    await boat.openLink("bx_1", link);
    expect(calls.map((c) => c.url)).toEqual(["https://boat.test/api/v1/sandboxes/bx_1/commands"]);
    const { command } = JSON.parse(calls[0]!.init.body as string) as { command: string };
    const [script, address] = [...command.matchAll(/'([A-Za-z0-9+/=]+)'/g)].map((m) => m[1]!);
    expect(atob(script!)).toBe(BOAT_OPEN_LINK_SCRIPT);
    expect(new TextDecoder().decode(Uint8Array.from(atob(address!), (c) => c.charCodeAt(0)))).toBe(link);
    expect(command).not.toContain("localhost");

    exitCode = BOAT_OPEN_LINK_NOT_RUNNING;
    const early = (await boat.openLink("bx_1", link).catch((e: unknown) => e)) as SandboxError;
    expect(early).toMatchObject({ kind: "retryable", providerCode: "screen_not_ready" });
    exitCode = 124;
    expect(((await boat.openLink("bx_1", link).catch((e: unknown) => e)) as SandboxError).providerCode).toBe("open_link_failed");
  });

  it("a stream that isn't up yet is retryable, and a key without `desktop` names it", async () => {
    for (const [status, code] of [
      [503, "browser_not_ready"],
      [409, "desktop_not_ready"],
      [400, "machine_not_running"]
    ] as const) {
      const { boat } = fakeBoat(() => boatErr(status, code));
      const error = await boat.screen("bx_1", { view: "desktop", theme: "dark" }).catch((e: unknown) => e);
      expect((error as SandboxError).kind, code).toBe("retryable");
    }
    // A success reply without a URL is the stream still being prepared.
    const { boat: preparing } = fakeBoat(() => jsonReply(200, { ok: true, type: "desktop.provisioning", provisioning: true }));
    expect(((await preparing.screen("bx_1", { view: "desktop", theme: "dark" }).catch((e: unknown) => e)) as SandboxError).kind).toBe("retryable");
    const { boat: scoped } = fakeBoat(() =>
      boatErr(403, "api_key_action_forbidden", { error: { code: "api_key_action_forbidden", details: { action: "desktop" } } })
    );
    const refused = (await scoped.screen("bx_1", { view: "desktop", theme: "dark" }).catch((e: unknown) => e)) as SandboxError;
    expect(refused).toMatchObject({ kind: "refused", action: "screen" });
    expect(sandboxUserMessage(refused, "show the screen")).toBe(
      "Your cloud provider said no: Halterio may not do this in your Boat account. Connect Boat again and allow “desktop”."
    );
  });

  it("only ever hands back an https page on Boat's sandbox domain", () => {
    expect(boatScreenUrl("https://a-desktop.on.boat.dev/stream.html#token=t")).toBe("https://a-desktop.on.boat.dev/stream.html?overlay=0#token=t");
    expect(boatScreenUrl("https://a-desktop.on.boat.dev/stream.html?x=1")).toBe("https://a-desktop.on.boat.dev/stream.html?x=1&overlay=0");
    for (const bad of ["http://a-desktop.on.boat.dev/stream.html", "https://on.boat.dev.evil.example/stream.html", "javascript:alert(1)", "", null, 7]) {
      expect(boatScreenUrl(bad), String(bad)).toBeUndefined();
    }
  });

  it("never forces a stop and resumes with the TTL", async () => {
    const { boat, calls } = fakeBoat(() => jsonReply(202, { ok: true, sandbox: { id: "bx_1", state: "archiving" } }));
    await boat.stop("bx_1");
    await boat.resume("bx_1", { ttlSeconds: 7200 });
    expect(JSON.parse(calls[0]!.init.body as string)).toEqual({});
    expect(JSON.parse(calls[1]!.init.body as string)).toEqual({ ttlSeconds: 7200 });
  });

  it("resumes a stopped sandbox on another size (a Cloud sandbox's resize)", async () => {
    const { boat, calls } = fakeBoat(() => jsonReply(202, { ok: true, sandbox: { id: "bx_1", state: "provisioning" } }));
    expect(boat.capabilities).toMatchObject({ gpu: false, resizeOnResume: true });
    await boat.resume("bx_1", { ttlSeconds: 21_600, machine: "large" });
    expect(calls[0]!.url).toMatch(/\/sandboxes\/bx_1\/resume$/);
    expect(JSON.parse(calls[0]!.init.body as string)).toEqual({ ttlSeconds: 21_600, type: "large" });
  });

  it("reads sandbox.state (not the action reply's status) and treats 404 as deleted", async () => {
    const { boat } = fakeBoat((call) =>
      call.url.endsWith("bx_gone")
        ? boatErr(404, "not_found")
        : jsonReply(200, { ok: true, type: "sandbox.info", status: "whatever", sandbox: { id: "bx_1", state: "archived" } })
    );
    expect(await boat.get("bx_1")).toEqual({ state: "stopped" });
    expect(await boat.get("bx_gone")).toEqual({ state: "deleted" });
  });

  it("names the permission a key or a sign-in wasn't given", async () => {
    const { boat } = fakeBoat(() =>
      boatErr(403, "api_key_action_forbidden", {
        message: "This API key cannot perform sandbox.resume.",
        error: { code: "api_key_action_forbidden", details: { action: "sandbox.resume" } }
      })
    );
    const error = await boat.resume("bx_1", { ttlSeconds: 7200 }).catch((e: unknown) => e);
    expect(error).toBeInstanceOf(SandboxError);
    expect(error).toMatchObject({ kind: "refused", providerCode: "api_key_action_forbidden", provider: "boat", action: "resume" });
    expect(error).not.toHaveProperty("billingUrl", expect.any(String));
    expect(classifyFailure(error, "wake Cloud")).toEqual({
      retryable: false,
      message: "Your cloud provider said no: Halterio may not do this in your Boat account. Connect Boat again and allow “sandbox.resume”."
    });
  });

  it("retries an at-once limit even when Boat says not to, and keeps Boat's words and request id", async () => {
    const { boat } = fakeBoat(() =>
      boatErr(429, "limit_reached", {
        message: "Too many sandboxes running at once.",
        retryable: false,
        requestId: "req_abc"
      })
    );
    const error = await boat.resume("bx_1", { ttlSeconds: 7200 }).catch((e: unknown) => e);
    expect(error).toMatchObject({ kind: "retryable", providerCode: "limit_reached" });
    expect(classifyFailure(error, "wake the Cloud sandbox")).toEqual({
      retryable: true,
      message: "Couldn't wake the Cloud sandbox: Boat refused the start: Too many sandboxes running at once. (limit_reached, req_abc); try again later"
    });
  });

  it("honors an explicit retryable hint and maps network failures to retryable", async () => {
    const hinted = fakeBoat(() => boatErr(503, "sandbox_unavailable", { retryable: false }));
    await expect(hinted.boat.stop("bx_1")).rejects.toMatchObject({ kind: "conflict" });
    const down = new BoatProvider({ apiKey: "k", fetch: async () => { throw new TypeError("connect ECONNREFUSED"); } });
    await expect(down.get("bx_1")).rejects.toMatchObject({ kind: "retryable", providerCode: "network" });
  });

  it("sends the person to Boat's billing when paying is the way out, and nowhere else", async () => {
    const refusal = async (billingUrl: unknown) => {
      const { boat } = fakeBoat(() => boatErr(402, "billing_required", { message: "Add a card to start machines.", billingUrl }));
      return (await boat.create(REQUEST).catch((e: unknown) => e)) as SandboxError;
    };
    expect(await refusal("https://boat.dev/dashboard?tab=billing&from=api")).toMatchObject({
      kind: "refused",
      message: "Add a card to start machines.",
      billingUrl: "https://boat.dev/dashboard?tab=billing&from=api"
    });
    expect((await refusal("https://checkout.stripe.com/c/pay_1")).billingUrl).toBe("https://checkout.stripe.com/c/pay_1");
    for (const odd of ["https://boat.dev.evil.example/pay", "http://boat.dev/pay", "javascript:alert(1)", "https://u:p@boat.dev/", undefined, 7]) {
      expect((await refusal(odd)).billingUrl, String(odd)).toBe("https://boat.dev/dashboard?tab=billing");
    }
  });

  it("never repeats the credential", async () => {
    const { boat } = fakeBoat(() => boatErr(401, "unauthorized", { message: "Bearer k is not valid" }));
    const error = (await boat.get("bx_1").catch((e: unknown) => e)) as SandboxError;
    expect(error).toMatchObject({ kind: "auth", message: "Boat no longer accepts Halterio’s access." });
  });

  it("pages through list", async () => {
    const { boat } = fakeBoat((call) =>
      new URL(call.url).searchParams.get("cursor")
        ? jsonReply(200, { ok: true, sandboxes: [{ id: "bx_2", state: "archived" }], pageInfo: { nextCursor: null, hasMore: false, limit: 200 } })
        : jsonReply(200, { ok: true, sandboxes: [{ id: "bx_1", state: "idle", createdAt: "2026-09-01T00:00:00Z" }], pageInfo: { nextCursor: "c2", hasMore: true, limit: 200 } })
    );
    const listed = [];
    for await (const s of boat.list()) listed.push(s);
    expect(listed).toEqual([
      { sandboxId: "bx_1", state: "ready", createdAt: Date.parse("2026-09-01T00:00:00Z") },
      { sandboxId: "bx_2", state: "stopped" }
    ]);
  });
});

describe("a person's Boat account", () => {
  const types = ["small", "default", "large", "xlarge"].map((type) => ({ type, available: true }));
  const LIMITS = { ok: true, canStart: true, checkoutRequired: false, trialComputeCapSeconds: null, machineTypes: types };
  /** Boat's reads for the check; `limits` and `orgs` as given. */
  const PERSONAL = { id: "4f1c2e0a-7b3d-4a6e-9c8b-2d5e1f0a3b7c", name: "Personal", type: "personal", active: true };
  const account = (limits: Record<string, unknown> = {}, orgs: { id: string; type?: string; active?: boolean }[] = [PERSONAL], config: Partial<BoatConfig> = {}, barred: string[] = []) =>
    fakeBoat((call) => {
      const org = new Headers(call.init.headers).get("x-boat-org");
      switch (pathOf(call)) {
        case "/me":
          return jsonReply(200, { ok: true, user: { login: "ada", email: "ada@example.com" } });
        case "/orgs":
          return jsonReply(200, { ok: true, orgs });
        case "/limits":
        case "/sandboxes":
          if (!org) return boatErr(400, "org_required");
          if (barred.includes(org) || !orgs.some((o) => (o.type === "personal" ? org === "personal" : o.id === org))) return boatErr(403, "api_key_org_mismatch");
          return jsonReply(200, pathOf(call) === "/limits" ? { ...LIMITS, ...limits } : { ok: true, sandboxes: [] });
        default:
          return boatErr(404, "not_found");
      }
    }, config);

  it("is named by its email and known by its login and place, with every size it can start", async () => {
    const { boat, calls } = account();
    expect(await boat.account()).toEqual({ accountKey: "ada/personal", signIn: "ada", account: "ada@example.com", capabilities: BOAT_CAPABILITIES, context: { org: "personal" } });
    expect(calls.every((c) => c.init.method === "GET")).toBe(true);
  });

  it("is known by its id where Boat says it: a login can be changed", async () => {
    const as = (login: string) =>
      fakeBoat((call) => {
        if (pathOf(call) === "/me") return jsonReply(200, { ok: true, user: { id: "usr_1", login, email: null } });
        return jsonReply(200, pathOf(call) === "/orgs" ? { ok: true, orgs: [PERSONAL] } : LIMITS);
      }).boat.account();
    expect(await as("ada")).toMatchObject({ accountKey: "usr_1/personal", signIn: "usr_1", account: "ada" });
    expect(await as("lovelace")).toMatchObject({ accountKey: "usr_1/personal", signIn: "usr_1", account: "lovelace" });
  });

  it("on a trial stops its machines within two hours and has the sizes a trial has", () => {
    const trial = boatCapabilities({ trialComputeCapSeconds: 36_000, machineTypes: types.map((t) => ({ ...t, available: t.type === "small" || t.type === "default" })) });
    expect(trial).toMatchObject({ ttlRequired: true, maxTtlSeconds: 7_200 });
    expect(trial.sizes.map((s) => s.id)).toEqual(["small", "default"]);
    // Never no size at all, whatever Boat's reply looks like.
    expect(boatCapabilities({ machineTypes: types.map((t) => ({ ...t, available: false })) }).sizes).toHaveLength(1);
    expect(boatCapabilities({}).sizes).toHaveLength(4);
  });

  it("connects without a plan, and says what is missing", async () => {
    expect((await account({ checkoutRequired: true, canStart: false }).boat.account()).problem).toEqual({
      message: "Your Boat account has no plan or trial yet. Start one at Boat.",
      billingUrl: "https://boat.dev/dashboard?tab=billing"
    });
    expect((await account({ canStart: false }).boat.account()).problem?.message).toBe("Boat won’t start a machine in your account right now. Its billing page says why.");
    expect((await account({ canStart: false, blockedReason: null, startBlockedReason: "You reached this month's spending cap." }).boat.account()).problem?.message).toBe(
      "Boat won’t start a machine in your account right now: You reached this month's spending cap."
    );
    expect((await account({ canStart: false, blockedReason: "spend_cap" }).boat.account()).problem?.message).not.toContain("spend_cap");
  });

  const ACME = { id: "team_1", name: "acme", type: "org", active: false };

  it("tells one login's Personal from its organization, and works in the active one", async () => {
    const personal = await account({}, [PERSONAL, ACME]).boat.account();
    expect(personal).toMatchObject({ accountKey: "ada/personal", account: "ada@example.com", context: { org: "personal" } });
    const { boat, calls } = account({}, [{ ...PERSONAL, active: false }, { ...ACME, active: true }]);
    expect(await boat.account()).toMatchObject({ accountKey: "ada/team_1", account: "ada@example.com (acme)", context: { org: "team_1" } });
    expect(new Headers(calls.at(-1)!.init.headers).get("x-boat-org")).toBe("team_1");
    await expect(account({}, []).boat.account()).rejects.toMatchObject({ kind: "refused", providerCode: "org_required" });
  });

  it("goes on to the place a key is for when it lists others", async () => {
    const { boat } = account({}, [PERSONAL, ACME], {}, ["personal"]);
    expect((await boat.account()).context).toEqual({ org: "team_1" });
  });

  it("checks a connection in its own place, whichever is active now", async () => {
    const orgs = [{ ...PERSONAL, active: false }, { ...ACME, active: true }];
    expect(await account({}, orgs, { org: "personal" }).boat.account()).toMatchObject({ accountKey: "ada/personal" });
    // Not another place instead of one it may no longer use.
    await expect(account({}, orgs, { org: "team_2" }).boat.account()).rejects.toMatchObject({ kind: "refused" });
  });

  it.each([
    [400, "environment_required", "Name one of: web, api"],
    // As Boat answered on 2026-12-23.
    [403, "api_key_sandbox_forbidden", "This token cannot start a sandbox with that environment: the person who connected it did not select its organization. Name an environment of a selected one."]
  ])("says where to tick what a create without Personal needs (%i %s)", async (status, code, message) => {
    const { boat } = fakeBoat(() => boatErr(status, code, { message }));
    await expect(boat.create(REQUEST)).rejects.toMatchObject({ kind: "refused", message: expect.stringMatching(/tick Personal/) });
  });

  it("takes no sign-in without Personal, which could make nothing, and leaves an organization's key alone", async () => {
    const orgs = [{ ...ACME, active: true }];
    await expect(account({}, orgs, { signedIn: true }).boat.account()).rejects.toMatchObject({ kind: "refused", message: expect.stringMatching(/tick Personal/) });
    expect((await account({}, orgs).boat.account()).context).toEqual({ org: "team_1" });
    expect((await account({}, [{ ...PERSONAL, active: false }, ...orgs], { signedIn: true }).boat.account()).context).toEqual({ org: "team_1" });
  });

  it("closes a shared machine it takes over, and only that", async () => {
    for (const [visibility, asked] of [["shared", ["/sandboxes/bx_1", "/sandboxes/bx_1/unshare"]], ["private", ["/sandboxes/bx_1"]]] as const) {
      const { boat, calls } = fakeBoat(() => jsonReply(200, { ok: true, sandbox: { id: "bx_1", state: "idle", visibility } }));
      await boat.claim("bx_1");
      expect(calls.map(pathOf)).toEqual(asked);
    }
  });

  it("passes on what a key may not read, and a key that is no key", async () => {
    const scoped = fakeBoat((call) => (pathOf(call) === "/me" ? jsonReply(403, { ok: false, code: "api_key_action_forbidden", message: "no", error: { details: { action: "account.read" } } }) : boatErr(500, "x")));
    await expect(scoped.boat.account()).rejects.toMatchObject({ kind: "refused", message: "Halterio may not do this in your Boat account. Connect Boat again and allow “account.read”." });
    await expect(fakeBoat(() => boatErr(401, "unauthorized")).boat.account()).rejects.toMatchObject({ kind: "auth" });
  });
});

describe("Boat vocabulary", () => {
  it.each([
    ["init", "provisioning"],
    ["provisioning", "provisioning"],
    ["provisioned", "provisioning"],
    ["cloning", "provisioning"],
    ["ready", "ready"],
    ["idle", "ready"],
    ["running", "ready"],
    ["archiving", "stopping"],
    ["archived", "stopped"],
    ["error", "error"],
    ["cancelled", "error"]
  ] as const)("state %s → %s", (state, normalized) => {
    expect(boatState(state)).toBe(normalized);
  });

  it.each([
    [0, "network", "retryable"],
    [503, "out_of_capacity", "retryable"],
    [502, "boat_direct_failed", "retryable"],
    [409, "idempotency_in_progress", "retryable"],
    [409, "boat_starting", "retryable"],
    [400, "machine_not_running", "retryable"],
    [429, "rate_limited", "retryable"],
    [409, "idempotency_key_reused", "conflict"],
    [409, "sandbox_not_ready", "conflict"],
    [404, "not_found", "notFound"],
    [410, "snapshot_data_expired", "notFound"],
    [403, "api_key_action_forbidden", "refused"],
    [401, "unauthorized", "auth"],
    [401, "http_401", "auth"],
    [402, "billing_required", "refused"],
    [403, "machine_class_plan_required", "refused"],
    [400, "trial_auto_stop_required", "refused"],
    [429, "limit_reached", "retryable"],
    [429, "member_limit_reached", "retryable"],
    [429, "daily_limit_reached", "refused"],
    [400, "invalid_json", "fatal"]
  ] as const)("%i %s → %s", (status, code, kind) => {
    expect(boatErrorKind(status, code)).toBe(kind);
  });

  it("a rate limit that lasts the day is a no", () => {
    expect(boatErrorKind(429, "rate_limited", true)).toBe("refused");
  });
});
