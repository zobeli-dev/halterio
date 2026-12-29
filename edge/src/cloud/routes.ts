/**
 * HTTP surface of the Cloud control plane (docs/design/cloud-device.md,
 * "HTTP contract"):
 *
 *   GET    /cloud/{orgId}                          account status (user)
 *   POST   /cloud/{orgId}/enable                   turn Cloud on (user)
 *   DELETE /cloud/{orgId}                          turn Cloud off: every session machine (user)
 *   PUT    /cloud/{orgId}/use                      any fields of `CloudUse` (cloud-use.ts): how agents use Cloud (user)
 *   *      /cloud/{orgId}/providers[/…]            the person's cloud providers (provider-routes.ts): user
 *   GET    /cloud/{orgId}/usage, …/billing         nothing to show: Halterio is free (released apps ask)
 *   GET    /cloud/{orgId}/projects                 Cloud projects (user)
 *   PUT    /cloud/{orgId}/projects/{spaceId}       add/update a project (user)
 *   DELETE /cloud/{orgId}/projects/{spaceId}       remove a project + its sessions (user)
 *   GET    /cloud/{orgId}/sessions                 sessions (user)
 *   POST   /cloud/{orgId}/sessions                 {chatId, spaceId}: a machine for a new chat (user)
 *   POST   /cloud/{orgId}/sessions/{chatId}/wake|sleep|retry (user)
 *   GET    /cloud/{orgId}/computers                Cloud computers, sizes, how agents use Cloud (user)
 *   POST   /cloud/{orgId}/computers                {machine?, provider?}: add one (user only)
 *   POST   /cloud/{orgId}/computers/{id}/start|stop|update (user only; start and update install the latest release)
 *   POST   /cloud/{orgId}/computers/{id}/pair      {name?}: a one-time pairing offer for the caller's app (user only)
 *   POST   /cloud/{orgId}/computers/{id}/repos     {repo}: let it reach that GitHub repository; {id} may be its engine's device id (user only)
 *   POST   /cloud/{orgId}/computers/{id}/open      {url}: opens it in the browser that `view: "browser"` plays (user only)
 *   POST   /cloud/{orgId}/computers/{id}/screen    {view: "desktop" | "browser", theme?}: a page that plays its screen, or {pending} (user only)
 *   DELETE /cloud/{orgId}/computers/{id}           delete it and its machine (user only)
 *   *      /cloud/{orgId}/sandboxes[/{id}[/…]]     Cloud sandboxes (sandbox-routes.ts): user, or a Cloud computer's sandbox token
 *   DELETE /cloud/{orgId}/sessions/{chatId}        delete that session's machine (user)
 *   POST   /runner/enroll                  pre-bearer: one-time code → key
 *   POST   /runner/token                   pre-bearer: signed ts → runner JWT
 *   POST   /runner/heartbeat               runner bearer
 *
 * Every route lands on the caller's OWN CloudAccount DO (`cloud1/{org}/{user}`,
 * org/user from the verified bearer — or, for the two pre-bearer runner
 * routes, from the body, where the DO's key/code check is the authentication).
 * Runner bearers never reach `/cloud/*` (runner-policy.ts).
 */
import type { Verified } from "../auth";
import type { Env } from "../env";
import { json, jsonError, readJsonBody } from "../http";
import type { CloudResult, RepoInput } from "./cloud-account";
import { parseUseChange } from "./cloud-use";
import { isEdgeOrigin } from "./install-script";
import { isControllerName } from "./computer-script";
import { COMPUTER_ID_RE, MAX_LINK_LENGTH, openableLink, REPO_RE, SCREEN_THEMES, SCREEN_VIEWS } from "./computers";
import { latestRelease, releasesUrlFor } from "./releases";
import { CLOUD_MODELS } from "./models";
import type { SandboxMachine, ScreenTheme, ScreenView } from "./sandbox-provider";
import { CLOUD_DEVICE_PREFIX, cloudAccountName } from "./policy";
import { handleHookManageRoute } from "./hook-routes";
import { providerRoute } from "./provider-routes";
import { sandboxRoute } from "./sandbox-routes";
import { SANDBOX_MACHINES } from "./sandboxes";

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const CLOUD_ID_RE = /^cloud-[A-Za-z0-9-]{1,100}$/;
const B64URL_RE = /^[A-Za-z0-9_-]{1,256}$/;
/** Runner bodies are a few ids, a code/key and a signature. */
const MAX_RUNNER_BODY = 4096;
const MAX_COUNT = 100_000;

type CloudEnv = Pick<
  Env,
  | "CLOUD_ACCOUNTS"
  | "CLOUD_PROVISION"
  | "CLOUD_WAKE"
  | "CLOUD_SLEEP"
  | "CLOUD_DELETE"
  | "CLOUD_COMPUTER"
  | "CLOUD_SANDBOX"
  | "CLOUD_RELEASES_URL"
  | "CLOUD_RETURN_ORIGINS"
  | "RELEASES"
  | "RUNNER_JWT_PRIVATE_KEY"
  | "AUTH_MODE"
  | "CLOUD_EDGE_URL"
  | "HOOKS_INTAKE"
  | "CLOUD_INDEX"
  | "VAULT"
  | "WORKOS_API_KEY"
>;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const unavailable = () => jsonError(503, "unavailable", "Cloud is not available on this server.");

const reply = <T>(result: CloudResult<T>): Response =>
  result.ok ? json(result.value) : jsonError(result.status, result.error, result.message, result.details);

const accountStub = (ns: NonNullable<Env["CLOUD_ACCOUNTS"]>, orgId: string, userId: string) =>
  ns.get(ns.idFromName(cloudAccountName(orgId, userId)));

/** Everything a Cloud lifecycle needs on this deployment. */
export const cloudAvailable = (env: CloudEnv): boolean =>
  Boolean(
    env.CLOUD_ACCOUNTS &&
      env.CLOUD_PROVISION &&
      env.CLOUD_WAKE &&
      env.CLOUD_SLEEP &&
      env.CLOUD_DELETE &&
      (env.RUNNER_JWT_PRIVATE_KEY || env.AUTH_MODE === "dev")
  );

const rpc = async <T>(run: () => Promise<CloudResult<T>>): Promise<Response> => {
  try {
    return reply(await run());
  } catch (e) {
    console.error("cloud rpc failed", String(e));
    return jsonError(503, "unavailable", "Cloud is temporarily unavailable; try again.");
  }
};

/**
 * `/runner/enroll` and `/runner/token` — routed BEFORE the bearer gate: the
 * engine has no bearer yet; possession of the enrollment code (or the
 * enrolled key's signature) is what authenticates it.
 */
export const handleRunnerPublicRoute = async (
  request: Request,
  env: CloudEnv,
  url: URL
): Promise<Response | undefined> => {
  const kind = url.pathname === "/runner/enroll" ? "enroll" : url.pathname === "/runner/token" ? "token" : undefined;
  if (!kind) return undefined;
  if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) return unavailable();
  const body = await readJsonBody(request, MAX_RUNNER_BODY);
  if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
  const { orgId, userId, deviceId } = body;
  if (typeof orgId !== "string" || !ID_RE.test(orgId)) return jsonError(400, "bad_request", "Bad orgId.");
  if (typeof userId !== "string" || !ID_RE.test(userId)) return jsonError(400, "bad_request", "Bad userId.");
  if (typeof deviceId !== "string" || !CLOUD_ID_RE.test(deviceId)) {
    return jsonError(400, "bad_request", "Bad deviceId.");
  }
  const stub = accountStub(ns, orgId, userId);
  if (kind === "enroll") {
    const { code, publicKey } = body;
    if (typeof code !== "string" || !B64URL_RE.test(code)) return jsonError(400, "bad_request", "Bad code.");
    if (typeof publicKey !== "string" || !B64URL_RE.test(publicKey)) {
      return jsonError(400, "bad_request", "Bad publicKey.");
    }
    return rpc(() => stub.enroll({ orgId, userId, deviceId, code, publicKey }));
  }
  const { ts, sig } = body;
  if (typeof ts !== "number" || !Number.isSafeInteger(ts)) return jsonError(400, "bad_request", "Bad ts.");
  if (typeof sig !== "string" || !B64URL_RE.test(sig)) return jsonError(400, "bad_request", "Bad sig.");
  // `link`: the computer's directory-read and device-room token
  // (cloud-account.ts `computerVaultToken`); `sandbox`: its token for the
  // Cloud sandboxes it hosts (sandbox-routes.ts); anything else is a vault
  // token.
  const scope = body.scope === "link" || body.scope === "sandbox" ? body.scope : undefined;
  if (body.scope !== undefined && scope === undefined) return jsonError(400, "bad_request", "Bad scope.");
  return rpc(() => stub.token({ orgId, userId, deviceId, ts, sig, ...(scope ? { scope } : {}) }));
};

const count = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isInteger(value) && value >= 0 && value <= MAX_COUNT ? value : undefined;

/** `/cloud/*` (user bearer) and `/runner/heartbeat` (runner bearer). */
export const handleCloudRoute = async (
  request: Request,
  env: CloudEnv,
  auth: Verified,
  url: URL
): Promise<Response | undefined> => {
  if (url.pathname === "/runner/heartbeat") {
    if (request.method !== "POST") return jsonError(405, "method_not_allowed", "POST only.");
    if (auth.kind !== "runner" || !auth.deviceId || !auth.orgId) {
      return jsonError(403, "forbidden", "Runner token required.");
    }
    const ns = env.CLOUD_ACCOUNTS;
    if (!ns) return unavailable();
    const body = await readJsonBody(request, MAX_RUNNER_BODY);
    if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
    const activeRuns = count(body.activeRuns);
    const clients = count(body.clients);
    if (activeRuns === undefined || clients === undefined) {
      return jsonError(400, "bad_request", "Expected {activeRuns, clients}.");
    }
    const runner = { orgId: auth.orgId, userId: auth.userId, deviceId: auth.deviceId };
    return rpc(() => accountStub(ns, runner.orgId, runner.userId).heartbeat(runner, { activeRuns, clients }));
  }

  const parts = url.pathname.split("/").filter(Boolean);
  if (parts[0] !== "cloud") return undefined;
  const orgId = parts[1];
  if (!orgId || !ID_RE.test(orgId)) return jsonError(404, "not_found", "Not found.");
  if (auth.orgId !== orgId) return jsonError(403, "forbidden", "Wrong organization.");
  // A runner acts for the chat its machine hosts (runner-policy.ts admits
  // only session routes; the CloudAccount checks each is its own delegate).
  const caller =
    auth.kind === "runner" && auth.deviceId ? { orgId, userId: auth.userId, deviceId: auth.deviceId } : { orgId, userId: auth.userId };
  const ns = env.CLOUD_ACCOUNTS;
  const rest = parts.slice(2);

  if (rest.length === 0 && request.method === "GET") {
    // An unconfigured deployment still answers status, so the UI can hide
    // the enable button instead of erroring.
    if (!ns) return json({ state: "off", awakeSessions: 0, maxAwakeSessions: 0, available: false });
    const available = cloudAvailable(env);
    return rpc(async () => {
      const status = await accountStub(ns, orgId, auth.userId).status(caller);
      return status.ok && !available && status.value.state === "off"
        ? { ok: true, value: { ...status.value, available: false } }
        : status;
    });
  }
  // Halterio is free: what released apps ask about plans and credits. Usage is
  // a 503 because apps up to 0.12.0 read any 2xx as a balance, and a zero one as
  // "Out of credits"; on a 503 they show nothing.
  if (rest.length === 1 && rest[0] === "usage" && request.method === "GET") {
    return jsonError(503, "unavailable", "Halterio is free now, so there is no usage to show.");
  }
  if (rest[0] === "billing") {
    if (rest.length === 1 && request.method === "GET") return json({ available: false });
    return jsonError(410, "gone", "Halterio is free now. Cloud runs in your own provider account.");
  }
  if (rest.length === 1 && rest[0] === "models" && request.method === "GET") {
    // Static (models.ts): readable whether or not this account turned Cloud on.
    return json({ models: CLOUD_MODELS });
  }
  if (rest[0] === "providers") return providerRoute(request, env, auth, orgId, rest, url);
  // Cloud sandboxes (sandbox-routes.ts): a person, or a Cloud computer's
  // `sandbox` token for the sandboxes it hosts.
  if (rest[0] === "sandboxes") return sandboxRoute(request, env, auth, orgId, rest);
  const hooksRouted = await handleHookManageRoute(request, env, auth, caller, rest, url);
  if (hooksRouted) return hooksRouted;
  if (rest[0] === "computers") return computerRoute(request, env, auth, caller, rest);
  if (!ns) return unavailable();
  const stub = accountStub(ns, orgId, auth.userId);
  // Session engines talk to the same origin the user's client used (or an
  // explicit override for dev tunnels).
  const edgeUrl = env.CLOUD_EDGE_URL ?? url.origin;

  if (rest.length === 0 && request.method === "DELETE") {
    return rpc(() => stub.destroy(caller));
  }
  if (rest.length === 1 && rest[0] === "use" && request.method === "PUT") {
    // The person's own word on what their agents may do.
    if (auth.kind !== "user") return jsonError(403, "forbidden", "Only a person changes how agents use Cloud.");
    const body = await readJsonBody(request, 1024);
    if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
    const parsed = parseUseChange(body);
    if (!parsed.ok) return jsonError(400, "bad_request", parsed.message);
    return rpc(() => stub.changeUse(caller, parsed.change));
  }
  if (rest.length === 1 && rest[0] === "enable" && request.method === "POST") {
    if (!cloudAvailable(env)) return unavailable();
    return rpc(() => stub.enable(caller));
  }

  if (rest[0] === "sessions") {
    if (rest.length === 1 && request.method === "GET") return rpc(async () => stub.listSessions(caller));
    if (rest.length === 1 && request.method === "POST") {
      if (!cloudAvailable(env)) return unavailable();
      if (!isEdgeOrigin(edgeUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_EDGE_URL.");
      const body = await readJsonBody(request, MAX_RUNNER_BODY);
      if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
      if (auth.kind === "runner") {
        // A delegate: the project and repository are the parent's.
        const { chatId, parentChatId, branch, config } = body;
        if (parentChatId === undefined) {
          return jsonError(403, "forbidden", "A Cloud machine starts sessions only for the chat it hosts.");
        }
        if (typeof chatId !== "string" || !ID_RE.test(chatId)) return jsonError(400, "bad_request", "Bad chatId.");
        if (typeof parentChatId !== "string" || !ID_RE.test(parentChatId)) return jsonError(400, "bad_request", "Bad parentChatId.");
        if (branch !== undefined && (typeof branch !== "string" || branch.length > 255)) return jsonError(400, "bad_request", "Bad branch.");
        if (config !== undefined && !isChildConfig(config)) {
          return jsonError(400, "bad_request", "Expected config {harness: codex | claude-code, …}.");
        }
        return rpc(() => stub.createChildSession(caller, chatId, parentChatId, edgeUrl, branch, config));
      }
      const { chatId, spaceId, repo, branch } = body;
      if (typeof chatId !== "string" || !ID_RE.test(chatId)) return jsonError(400, "bad_request", "Bad chatId.");
      if (typeof spaceId !== "string" || !ID_RE.test(spaceId)) return jsonError(400, "bad_request", "Bad spaceId.");
      // The repository (the project's GitHub origin) and the branch the
      // session starts from; the DO validates both.
      if (!isObject(repo)) return jsonError(400, "bad_request", "Expected repo {fullName, cloneUrl, defaultBranch}.");
      if (branch !== undefined && (typeof branch !== "string" || branch.length > 255)) {
        return jsonError(400, "bad_request", "Bad branch.");
      }
      return rpc(() => stub.createSession(caller, chatId, spaceId, repo as unknown as RepoInput, edgeUrl, branch));
    }
    const chatId = rest[1];
    if (!chatId || !ID_RE.test(chatId)) return jsonError(404, "not_found", "Not found.");
    if (rest.length === 2 && request.method === "DELETE") return rpc(() => stub.deleteSession(caller, chatId));
    if (rest.length === 3 && request.method === "POST") {
      if (rest[2] === "wake") return rpc(() => stub.wakeSession(caller, chatId));
      if (rest[2] === "sleep") return rpc(() => stub.sleepSession(caller, chatId));
      if (rest[2] === "retry") {
        if (!isEdgeOrigin(edgeUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_EDGE_URL.");
        return rpc(() => stub.retrySession(caller, chatId, edgeUrl));
      }
    }
  }
  return jsonError(404, "not_found", "Not found.");
};

/** Cloud computers are a person's: a machine (runner) never adds, starts,
 * stops or deletes one, and an agent reaches them only as devices. */
const computerRoute = async (
  request: Request,
  env: CloudEnv,
  auth: Verified,
  caller: { orgId: string; userId: string },
  rest: string[]
): Promise<Response> => {
  if (auth.kind !== "user") return jsonError(403, "forbidden", "Only a person manages Cloud computers.");
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) return unavailable();
  const stub = accountStub(ns, caller.orgId, caller.userId);
  const releasesUrl = releasesUrlFor(env, request.url);
  // Where a computer's engine enrolls its vault identity (API keys).
  const edgeUrl = env.CLOUD_EDGE_URL ?? new URL(request.url).origin;
  const vaultEdge = isEdgeOrigin(edgeUrl) ? edgeUrl : undefined;
  if (rest.length === 1 && request.method === "GET") {
    const latest = isEdgeOrigin(releasesUrl) ? await latestRelease(env, releasesUrl, new URL(request.url).origin) : undefined;
    return rpc(() => stub.listComputers(caller, latest));
  }
  if (rest.length === 1 && request.method === "POST") {
    if (!computersAvailable(env)) return unavailable();
    const body = await readJsonBody(request, 1024);
    if (body !== undefined && body !== null && !isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
    const machine = isObject(body) && body.machine !== undefined ? body.machine : "default";
    if (typeof machine !== "string" || !(SANDBOX_MACHINES as readonly string[]).includes(machine)) {
      return jsonError(400, "bad_request", `machine must be one of ${SANDBOX_MACHINES.join(", ")}.`);
    }
    const provider = isObject(body) ? body.provider : undefined;
    if (provider !== undefined && (typeof provider !== "string" || !ID_RE.test(provider))) return jsonError(400, "bad_request", "Bad provider.");
    if (!isEdgeOrigin(releasesUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_RELEASES_URL.");
    return rpc(() => stub.createComputer(caller, machine as SandboxMachine, releasesUrl, vaultEdge, provider));
  }
  const id = rest[1];
  // The apps know a computer by its device id where they ask it to clone.
  if (id && ID_RE.test(id) && rest.length === 3 && rest[2] === "repos" && request.method === "POST") {
    const body = await readJsonBody(request, 1024);
    const repo = isObject(body) ? body.repo : undefined;
    if (typeof repo !== "string" || !REPO_RE.test(repo)) return jsonError(400, "bad_request", "Expected {repo: owner/name}.");
    return rpc(() => stub.allowComputerRepo(caller, id, repo));
  }
  if (!id || !COMPUTER_ID_RE.test(id)) return jsonError(404, "not_found", "Not found.");
  if (rest.length === 2 && request.method === "DELETE") return rpc(() => stub.computerAction(caller, id, "delete"));
  if (rest.length === 3 && request.method === "POST" && rest[2] === "pair") {
    const body = await readJsonBody(request, 1024);
    const name = isObject(body) && body.name !== undefined ? body.name : "Halterio";
    if (!isControllerName(name)) return jsonError(400, "bad_request", "name: letters, digits, spaces, . _ -, up to 63.");
    // The asking computer's id in the account directory (D-05).
    const deviceId = isObject(body) ? body.deviceId : undefined;
    if (deviceId !== undefined && (typeof deviceId !== "string" || !ID_RE.test(deviceId))) {
      return jsonError(400, "bad_request", "Bad deviceId.");
    }
    return rpc(() => stub.pairComputer(caller, id, name, deviceId));
  }
  if (rest.length === 3 && request.method === "POST" && rest[2] === "screen") {
    const body = await readJsonBody(request, 1024);
    const view = isObject(body) ? body.view : undefined;
    const theme = isObject(body) && body.theme !== undefined ? body.theme : "dark";
    if (typeof view !== "string" || !(SCREEN_VIEWS as readonly string[]).includes(view)) {
      return jsonError(400, "bad_request", `view must be one of ${SCREEN_VIEWS.join(", ")}.`);
    }
    if (typeof theme !== "string" || !(SCREEN_THEMES as readonly string[]).includes(theme)) {
      return jsonError(400, "bad_request", `theme must be one of ${SCREEN_THEMES.join(", ")}.`);
    }
    return rpc(() => stub.screenComputer(caller, id, view as ScreenView, theme as ScreenTheme));
  }
  if (rest.length === 3 && request.method === "POST" && rest[2] === "open") {
    const body = await readJsonBody(request, 3 * MAX_LINK_LENGTH);
    const url = openableLink(isObject(body) ? body.url : undefined);
    if (url === undefined) return jsonError(400, "bad_request", "url: an http or https address without a sign-in in it.");
    return rpc(() => stub.openComputerLink(caller, id, url));
  }
  if (rest.length === 3 && request.method === "POST" && (rest[2] === "start" || rest[2] === "stop" || rest[2] === "update")) {
    const action = rest[2];
    if (action !== "stop" && !isEdgeOrigin(releasesUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_RELEASES_URL.");
    return rpc(() =>
      action === "stop" ? stub.computerAction(caller, id, action) : stub.computerAction(caller, id, action, releasesUrl, vaultEdge)
    );
  }
  return jsonError(404, "not_found", "Not found.");
};

/** What creating a Cloud computer needs on this deployment. */
const computersAvailable = (env: CloudEnv): boolean =>
  Boolean(env.CLOUD_ACCOUNTS && env.CLOUD_COMPUTER);

/**
 * A user nudged `/device/{deviceId}` — a send to a chat hosted there. `queue`
 * is the nudge itself: it goes out untouched, at once (nudges queue in the
 * DeviceRoom and replay once the engine is back). If the device is one of the
 * caller's own sleeping Cloud sessions, its account DO also wakes that
 * session's machine. Only sends wake a session; dials (viewing a chat) never
 * do. The DO is the caller's own, so another user's device id is simply not
 * found there.
 *
 * A machine that can't wake because its account needs the person (402), or
 * because agents run as many as the person lets them (409 `agent_maximum`), is
 * the answer in place of the queue's: a send must not look delivered while
 * nothing runs it. The nudge stays queued either way, and at the maximum the
 * machine wakes by itself once there is room.
 */
export const nudgeDevice = async (
  env: Pick<Env, "CLOUD_ACCOUNTS">,
  ctx: Pick<ExecutionContext, "waitUntil">,
  auth: Verified,
  deviceId: string,
  queue: () => Promise<Response>
): Promise<Response> => {
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns || auth.kind !== "user" || !auth.orgId || !deviceId.startsWith(CLOUD_DEVICE_PREFIX)) return queue();
  const caller = { orgId: auth.orgId, userId: auth.userId };
  const refusal = accountStub(ns, caller.orgId, caller.userId)
    .autoWake(caller, deviceId)
    .then((woken) => (woken.ok || (woken.status !== 402 && woken.details?.code !== "agent_maximum") ? undefined : woken))
    .catch((e: unknown) => {
      console.warn("cloud auto-wake failed", String(e));
      return undefined;
    });
  ctx.waitUntil(refusal);
  let timer: ReturnType<typeof setTimeout>;
  const late = new Promise<undefined>((resolve) => {
    timer = setTimeout(() => resolve(undefined), WAKE_ANSWER_MS);
  });
  try {
    const [queued, refused] = await Promise.all([queue(), Promise.race([refusal, late])]);
    if (!queued.ok || !refused) return queued;
    await queued.body?.cancel();
    return jsonError(refused.status, refused.error, refused.message, refused.details);
  } finally {
    clearTimeout(timer!);
  }
};

/** How long a send waits to hear whether its machine wakes (its callers give
 * up after 10 s). */
const WAKE_ANSWER_MS = 5_000;

/** A delegate's agent settings: Cloud runs Codex and Claude Code; the rest is
 * the host's to validate (it ignores what it doesn't know). Bounded. */
const isChildConfig = (config: unknown): config is Record<string, unknown> =>
  isObject(config) &&
  (config.harness === "codex" || config.harness === "claude-code") &&
  JSON.stringify(config).length <= 4096;
