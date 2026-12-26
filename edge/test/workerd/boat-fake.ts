/**
 * A fake Boat API for the workerd tier, installed as Miniflare's
 * `outboundService` (it runs in Node, in the vitest process). Everything the
 * Worker, the CloudDevice DO and the Workflows fetch from `https://boat.test`
 * lands here; any other host fails loudly.
 *
 * Lifecycle: create → `provisioning`, which turns `idle` on the next GET;
 * stop → `archiving` → `archived` on the next GET; resume → `provisioning`.
 *
 * Accounts: the bearer decides whose machines are seen. `boat_{account}` (or
 * `boat_{account}.{n}`, another key of it) is a person's account; anything
 * else is refused. `test-boat-key` is Halterio's own, `halterio`. A machine
 * of another account is "not found", as at Boat. An account has places, each
 * with its own machines: `personal`, and the organizations of `orgs`.
 *
 * Test controls (plain HTTP from inside the tests):
 *   GET  https://boat.test/__state            sandboxes + call log
 *   POST https://boat.test/__fail             {sandboxId?, account?, op, status, code, action?, times?, late?}; `late`: it was done, and the answer says it wasn't
 *   POST https://boat.test/__clear            {sandboxId?, account?}: drop its pending injected failures
 *   POST https://boat.test/__account          {account, revoked?: keys, limits?, orgs?, login?: its name now, id?}
 *   POST https://boat.test/__set              {sandboxId, state?, quiesceExit?, idle?, halterio?, installExit?, installDeferred?, deliver?, visibility?, deleted?, offerId?, offerKey?, boundPorts?}
 *   POST https://boat.test/__extra            {id, state, createdAt, account?}: a sandbox nobody created via the API (Halterio's own account)
 */
import { Response, type Request } from "miniflare";

interface FakeSandbox {
  id: string;
  account: string;
  place: string;
  name: string;
  visibility: string;
  labels: Record<string, string>;
  state: string;
  /** Its size; a resume with `type` changes it. */
  type: string;
  createdAt: string;
  env: Record<string, string>;
  ttlSeconds: number | null;
  deleted: boolean;
  /** Ports a server holds on every interface (a loopback relay can't). */
  boundPorts?: number[];
  /** Exit status of `halterio quiesce` (75 = the engine is busy). */
  quiesceExit?: number;
  /** What `halterio idle --json` prints (absent: an engine without it). */
  idle?: Record<string, unknown>;
  /** The release the Cloud computer installer reports (default 0.5.0). */
  halterio?: string;
  /** The installer's exit status (default 0). */
  installExit?: number;
  /** Set: the installer reports it deferred a switch (a busy engine). */
  installDeferred?: string;
  /** What `halterio automations deliver` answers (default: it ran). */
  deliver?: { exitCode: number; stdout: string; stderr?: string };
  /** What `halterio bot deliver` answers (default: Accepted). */
  botDeliver?: { exitCode: number; stdout: string; stderr?: string };
  /** The device id and Direct Link key its pairing offers name (default:
   * `dev-{id}` and [`fakeHostKey`]). */
  offerId?: string;
  offerKey?: string;
}

/** The Direct Link key a fake sandbox's engine reports: 43 base64url characters. */
export const fakeHostKey = (sandboxId: string): string => `k${sandboxId.replace(/[^A-Za-z0-9]/g, "")}`.padEnd(43, "A").slice(0, 43);

interface Account {
  revoked?: string[];
  /** What `GET /me` says it is called (default: its key's name), and its id
   * (default: none). */
  login?: string;
  id?: string;
  /** Over what `GET /limits` answers. */
  limits?: Record<string, unknown>;
  /** The places its credential covers (default: Personal); more than one
   * wants `X-Boat-Org`. */
  orgs?: { id: string; name: string; type?: string; active?: boolean }[];
}

interface Call {
  account: string;
  method: string;
  path: string;
  sandboxId?: string;
  query?: Record<string, string>;
  body?: unknown;
  headers: Record<string, string>;
}

interface Failure {
  sandboxId?: string;
  /** Only this account's call: test files run at the same time. */
  account?: string;
  op: string;
  status: number;
  code: string;
  action?: string;
  times: number;
  late?: boolean;
}

const ALPHABET = "23456789abcdefghjkmnpqrstuvwxyz";

export const createBoatFake = () => {
  const sandboxes = new Map<string, FakeSandbox>();
  const byKey = new Map<string, string>();
  const calls: Call[] = [];
  const failures: Failure[] = [];
  const accounts = new Map<string, Account>();

  const reply = (status: number, body: unknown) =>
    new Response(JSON.stringify(body), { status, headers: { "content-type": "application/json" } });
  const error = (status: number, code: string, message = code, action?: string) =>
    reply(status, {
      ok: false,
      type: "sandbox.error",
      status,
      code,
      message,
      error: { code, message, status, ...(action ? { details: { action } } : {}) },
      requestId: "req_test"
    });
  const view = (s: FakeSandbox) => ({
    id: s.id,
    name: s.name,
    labels: s.labels,
    state: s.state,
    type: s.type,
    visibility: s.visibility,
    createdAt: s.createdAt,
    archiveAfter: null,
    desktopAvailable: false,
    snapshotAvailable: true
  });
  const injected = (account: string, op: string, sandboxId?: string, late = false) => {
    const i = failures.findIndex((f) => f.op === op && (f.late ?? false) === late && (!f.sandboxId || f.sandboxId === sandboxId) && (!f.account || f.account === account));
    if (i < 0) return undefined;
    const f = failures[i]!;
    if (--f.times <= 0) failures.splice(i, 1);
    return error(f.status, f.code, `${f.code} (injected)`, f.action);
  };
  const newId = () => {
    let id = "bx_";
    for (let i = 0; i < 8; i++) id += ALPHABET[Math.floor(Math.random() * ALPHABET.length)];
    return id;
  };

  return async (request: Request): Promise<Response> => {
    const url = new URL(request.url);
    if (url.hostname !== "boat.test") return new Response(`unexpected outbound fetch ${url}`, { status: 599 });
    const text = request.method === "GET" || request.method === "HEAD" ? "" : await request.text();
    const body = text ? JSON.parse(text) : undefined;

    // ── test controls ──
    if (url.pathname === "/__state") {
      return reply(200, { sandboxes: [...sandboxes.values()], calls });
    }
    if (url.pathname === "/__fail") {
      failures.push({ times: 1, ...body });
      return reply(200, { ok: true });
    }
    if (url.pathname === "/__clear") {
      failures.splice(0, failures.length, ...failures.filter((f) => f.sandboxId !== body.sandboxId || f.account !== body.account));
      return reply(200, { ok: true });
    }
    if (url.pathname === "/__set") {
      const s = sandboxes.get(body.sandboxId);
      if (!s) return reply(404, { ok: false });
      for (const key of ["state", "quiesceExit", "idle", "halterio", "installExit", "installDeferred", "deliver", "botDeliver", "offerId", "offerKey", "boundPorts", "visibility", "deleted"] as const) {
        if (body[key] !== undefined) (s as unknown as Record<string, unknown>)[key] = body[key];
      }
      return reply(200, { ok: true });
    }
    if (url.pathname === "/__extra") {
      sandboxes.set(body.id, { id: body.id, account: body.account ?? "halterio", place: body.place ?? "personal", visibility: body.visibility ?? "private", name: body.id, labels: {}, state: body.state, type: "default", createdAt: body.createdAt, env: {}, ttlSeconds: null, deleted: false });
      return reply(200, { ok: true });
    }
    if (url.pathname === "/__account") {
      const { account, ...change } = body;
      accounts.set(account, { ...accounts.get(account), ...change });
      return reply(200, { ok: true });
    }

    // ── the API ──
    const token = (request.headers.get("authorization") ?? "").replace(/^Bearer /, "");
    const account = token === "test-boat-key" ? "halterio" : /^boat_([A-Za-z0-9-]+)(?:\.\d+)?$/.exec(token)?.[1];
    const settings = accounts.get(account ?? "");
    if (!account || settings?.revoked?.includes(token)) return error(401, "unauthorized");
    const path = url.pathname.replace(/^\/api\/v1/, "");
    if (path === "/me") return reply(200, { ok: true, user: { ...(settings?.id ? { id: settings.id } : {}), login: settings?.login ?? account, email: `${account}@boat.test` } });
    const orgs = settings?.orgs ?? [{ id: "0a1b2c3d-0000-4000-8000-000000000000", name: "Personal", type: "personal", active: true }];
    if (path === "/orgs") return reply(200, { ok: true, orgs });
    const places = orgs.map((o) => (o.type === "personal" ? "personal" : o.id));
    const place = request.headers.get("x-boat-org") ?? (places.length > 1 ? undefined : places[0]);
    if (!place) return error(400, "org_required");
    if (!places.includes(place)) return error(403, "api_key_org_mismatch");
    if (path === "/limits") {
      const failure = injected(account, "limits");
      if (failure) return failure;
      return reply(200, { ok: true, canStart: true, checkoutRequired: false, trialComputeCapSeconds: null, machineTypes: ["small", "default", "large", "xlarge"].map((type) => ({ type, available: true })), ...settings?.limits });
    }
    const m = /^\/sandboxes(?:\/(bx_[a-z0-9]+))?(?:\/([a-z]+))?$/.exec(path);
    if (!m) return error(404, "not_found");
    const [, id, action] = m;
    calls.push({
      account,
      method: request.method,
      path,
      ...(id ? { sandboxId: id } : {}),
      ...(url.search ? { query: Object.fromEntries(url.searchParams) } : {}),
      ...(body === undefined ? {} : { body }),
      headers: Object.fromEntries([...request.headers].filter(([k]) => k.startsWith("x-") || k === "idempotency-key"))
    });

    if (!id && request.method === "POST") {
      const failure = injected(account, "create");
      if (failure) return failure;
      const header = request.headers.get("idempotency-key");
      const key = header && `${account}/${place}/${header}`;
      if (key && byKey.has(key)) {
        const existing = sandboxes.get(byKey.get(key)!)!;
        if (JSON.stringify(existing.env) !== JSON.stringify(body.env ?? {})) return error(409, "idempotency_key_reused");
        return reply(202, { ok: true, type: "sandbox.created", status: existing.state, sandbox: view(existing) });
      }
      const sandbox: FakeSandbox = {
        id: newId(),
        account,
        place,
        name: body.name ?? "",
        visibility: place === "personal" ? "private" : (body.visibility ?? "shared"),
        labels: body.labels ?? {},
        state: "provisioning",
        type: body.type ?? "default",
        createdAt: new Date().toISOString(),
        env: body.env ?? {},
        ttlSeconds: body.ttlSeconds ?? 3600,
        deleted: false
      };
      sandboxes.set(sandbox.id, sandbox);
      if (key) byKey.set(key, sandbox.id);
      const lost = injected(account, "create", undefined, true);
      if (lost) return lost;
      return reply(202, { ok: true, type: "sandbox.created", status: "provisioning", sandbox: view(sandbox) });
    }
    if (!id && request.method === "GET") {
      const failure = injected(account, "list");
      if (failure) return failure;
      const all = [...sandboxes.values()].filter((s) => s.account === account && s.place === place && !s.deleted && (url.searchParams.get("name") ?? s.name) === s.name).map(view);
      return reply(200, { ok: true, type: "sandbox.list", sandboxes: all, pageInfo: { nextCursor: null, hasMore: false, limit: 200 } });
    }

    const sandbox = id ? sandboxes.get(id) : undefined;
    if (!sandbox || sandbox.deleted || sandbox.account !== account || sandbox.place !== place) return error(404, "not_found");
    const op = action ?? request.method.toLowerCase();
    const failure = injected(account, op, sandbox.id);
    if (failure) return failure;

    switch (`${request.method} ${action ?? ""}`) {
      case "GET ": {
        if (sandbox.state === "provisioning") sandbox.state = "idle";
        else if (sandbox.state === "archiving") sandbox.state = "archived";
        return reply(200, { ok: true, type: "sandbox.info", sandbox: view(sandbox) });
      }
      case "PATCH ":
        sandbox.ttlSeconds = body.ttlSeconds;
        return reply(200, { ok: true, type: "sandbox.info", sandbox: view(sandbox) });
      case "DELETE ":
        if (request.headers.get("x-ascii-confirm-delete") !== sandbox.id) return error(409, "confirm_required");
        sandbox.deleted = true;
        return reply(202, { ok: true, type: "sandbox.deleting", operation: { id: `bdop_${sandbox.id}`, status: "pending", stage: "removing" } });
      case "POST unshare":
        sandbox.visibility = "private";
        return reply(200, { ok: true, type: "sandbox.info", sandbox: view(sandbox) });
      case "POST stop":
        if (sandbox.state !== "archived") sandbox.state = "archiving";
        return reply(202, { ok: true, type: "sandbox.stopping", status: "archiving", sandbox: view(sandbox) });
      case "POST resume":
        if (body?.type !== undefined && sandbox.state !== "archived") return error(409, "sandbox_running_stop_first");
        if (body?.type !== undefined) sandbox.type = body.type;
        sandbox.state = "provisioning";
        if (body?.ttlSeconds !== undefined) sandbox.ttlSeconds = body.ttlSeconds;
        return reply(202, { ok: true, type: "sandbox.resuming", status: "resuming", sandbox: view(sandbox) });
      case "POST commands": {
        const quiesce = typeof body?.command === "string" && body.command.includes(" quiesce");
        const exitCode = quiesce ? (sandbox.quiesceExit ?? 0) : 0;
        if (typeof body?.command === "string" && body.command.startsWith("halterio idle")) {
          const report = sandbox.idle ?? { unsupported: true };
          return reply(200, { ok: true, type: "command.finished", success: true, exitCode: 0, stdout: `${JSON.stringify(report)}\n`, stderr: "", timedOut: false });
        }
        if (typeof body?.command === "string" && body.command.includes("halterio bot deliver ")) {
          const d = sandbox.botDeliver ?? { exitCode: 0, stdout: "Accepted\n" };
          return reply(200, { ok: true, type: "command.finished", success: d.exitCode === 0, exitCode: d.exitCode, stdout: d.stdout, stderr: d.stderr ?? "", timedOut: false });
        }
        if (typeof body?.command === "string" && body.command.includes("halterio automations deliver ")) {
          // A webhook call handed over (hooks.ts), as the CLI prints its verdict.
          const d = sandbox.deliver ?? { exitCode: 0, stdout: "Ran: run r_fake\n" };
          return reply(200, { ok: true, type: "command.finished", success: d.exitCode === 0, exitCode: d.exitCode, stdout: d.stdout, stderr: d.stderr ?? "", timedOut: false });
        }
        if (typeof body?.command === "string" && body.command.includes("HALTERIO_RELEASES_URL=")) {
          // The Cloud computer installer (computer-script.ts), as it reports.
          const code = sandbox.installExit ?? 0;
          const stdout = `installed\n${sandbox.installDeferred ? `halterio-deferred ${sandbox.installDeferred}\n` : ""}halterio-version ${sandbox.halterio ?? "0.5.0"}\n`;
          return reply(200, { ok: true, type: "command.finished", success: code === 0, exitCode: code, stdout: code === 0 ? stdout : "", stderr: code === 0 ? "" : "curl: (22) 503", timedOut: false });
        }
        if (typeof body?.command === "string" && body.command.includes("HALTERIO_CONTROLLER_NAME=")) {
          // A Cloud computer's pairing offer, as `halterio remote pair --json` prints it.
          const offer = { event: "offer", uri: `halterio://pair?v=1&d=${sandbox.offerId ?? `dev-${sandbox.id}`}&k=${sandbox.offerKey ?? fakeHostKey(sandbox.id)}&s=secret` };
          return reply(200, { ok: true, type: "command.finished", success: true, exitCode: 0, stdout: `${JSON.stringify(offer)}\n`, stderr: "", timedOut: false });
        }
        // As Boat answers a command that ran but failed: ok, not success.
        return reply(200, { ok: true, type: "command.finished", success: exitCode === 0, exitCode, stdout: "ok", stderr: exitCode === 0 ? "" : "busy: a turn is in flight", timedOut: false });
      }
      case "POST host":
        // As Boat answers a loopback relay for a port a server already holds
        // on every interface (seen live, HC20).
        if (body.localhost === true && sandbox.boundPorts?.includes(body.port)) {
          return error(400, "host_relay_failed", `The sandbox could not relay this port to localhost: port ${body.port}: listen EADDRINUSE: address already in use 192.168.122.33:${body.port}. Upgrade the sandbox agent, or bind the service to 0.0.0.0.`);
        }
        calls.push({ account, method: "HOSTED", path: `${body.port}`, sandboxId: sandbox.id, body: { localhost: body.localhost } });
        return reply(200, {
          ok: true,
          type: "port.hosted",
          port: body.port,
          url: `https://${sandbox.id}-${body.port}.on.boat.test${body.public ? "" : "?_token=secret"}`,
          access: body.public ? "public" : "private"
        });
      case "POST desktop":
      case "POST browser": {
        // As Boat signs a stream page (docs.boat.dev/desktop-streaming).
        if (!["idle", "ready", "running"].includes(sandbox.state)) return error(400, "machine_not_running");
        const theme = url.searchParams.get("theme") ?? "light";
        const query = `hostId=1&appId=2&theme=${theme}&width=1920&height=1080&fps=60#token=stream-secret`;
        return reply(
          200,
          action === "desktop"
            ? { ok: true, type: "desktop.url", success: true, desktopUrl: `https://${sandbox.id}-desktop.on.boat.dev/stream.html?${query}` }
            : { ok: true, success: true, browserUrl: `https://${sandbox.id}-8190.on.boat.dev/stream.html?_token=port-secret&${query}` }
        );
      }
      default:
        return error(404, "not_found");
    }
  };
};
