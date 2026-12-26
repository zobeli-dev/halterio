/**
 * HTTP surface of Cloud sandboxes (docs/design/cloud-sandboxes-edge.md):
 *
 *   GET    /cloud/{org}/sandboxes                  list, how agents use Cloud, sizes, gpu
 *   POST   /cloud/{org}/sandboxes                  {key, sessionId, hostDeviceId, name?, sessionTitle?, hostName?, needs?, machine?}
 *   POST   /cloud/{org}/sandboxes/{id}/start|stop
 *   POST   /cloud/{org}/sandboxes/{id}/resize      {needs?, machine?} → view & {fresh}
 *   POST   /cloud/{org}/sandboxes/{id}/pair        {deviceId} → {link, address, name}
 *   POST   /cloud/{org}/sandboxes/{id}/activity    {run?, sessionTitle?, ports?, busy?, alive?} → 204
 *   POST   /cloud/{org}/sandboxes/{id}/port        {port} → {port, url, public}
 *   POST   /cloud/{org}/sandboxes/{id}/screen      {view, theme?}
 *   DELETE /cloud/{org}/sandboxes/{id}             → 204 (idempotent)
 *
 * Callers: a person (WorkOS bearer), or a Cloud computer's engine with its
 * `sandbox` runner token (runner-policy.ts admits that token here and
 * nowhere else); the CloudAccount then limits it to the sandboxes it hosts.
 * Every other runner token is refused before it gets here.
 */
import type { Verified } from "../auth";
import type { Env } from "../env";
import { json, jsonError, readJsonBody } from "../http";
import { cloudAccountName } from "./policy";
import { isEdgeOrigin } from "./install-script";
import { SCREEN_THEMES, SCREEN_VIEWS } from "./computers";
import { releasesUrlFor } from "./releases";
import type { BookResult, SandboxCaller } from "./sandbox-book";
import type { SandboxMachine, ScreenTheme, ScreenView } from "./sandbox-provider";
import { SANDBOX_ID_RE, SANDBOX_KEY_RE, SANDBOX_MACHINES, SANDBOX_NAME_RE, type SandboxNeeds, type SandboxPort, type SandboxRun } from "./sandboxes";

type SandboxEnv = Pick<Env, "CLOUD_ACCOUNTS" | "CLOUD_SANDBOX" | "CLOUD_RELEASES_URL" | "CLOUD_EDGE_URL">;

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
const MAX_BODY = 8 * 1024;
const MAX_TITLE = 200;
const MAX_HOST_NAME = 100;
/** Later than any plausible ms timestamp: year 2286. */
const MAX_TS = 10_000_000_000_000;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

/** Printable text, one line, at most `max` characters; undefined if absent,
 * null if malformed. */
const text = (value: unknown, max: number): string | undefined | null => {
  if (value === undefined) return undefined;
  if (typeof value !== "string") return null;
  const clean = value.replace(/[\u0000-\u001f\u007f]+/g, " ").trim();
  return clean.length <= max ? clean : clean.slice(0, max);
};

const positive = (value: unknown, max: number): number | undefined | null =>
  value === undefined ? undefined : typeof value === "number" && Number.isFinite(value) && value > 0 && value <= max ? value : null;

const parseNeeds = (value: unknown): SandboxNeeds | undefined | null => {
  if (value === undefined) return undefined;
  if (!isObject(value)) return null;
  const vcpu = positive(value.vcpu, 1024);
  const memoryGb = positive(value.memoryGb, 4096);
  if (vcpu === null || memoryGb === null) return null;
  if (value.gpu !== undefined && typeof value.gpu !== "boolean") return null;
  return {
    ...(vcpu !== undefined ? { vcpu } : {}),
    ...(memoryGb !== undefined ? { memoryGb } : {}),
    ...(value.gpu !== undefined ? { gpu: value.gpu } : {})
  };
};

const parseMachine = (value: unknown): SandboxMachine | undefined | null =>
  value === undefined ? undefined : typeof value === "string" && (SANDBOX_MACHINES as readonly string[]).includes(value) ? (value as SandboxMachine) : null;

const timestamp = (value: unknown): number | undefined =>
  typeof value === "number" && Number.isSafeInteger(value) && value >= 0 && value < MAX_TS ? value : undefined;

const parseRun = (value: unknown): SandboxRun | undefined | null => {
  if (value === undefined) return undefined;
  if (!isObject(value)) return null;
  const { id, command, startedAt, endedAt, exitCode } = value;
  if (typeof id !== "string" || !SANDBOX_KEY_RE.test(id) || typeof command !== "string") return null;
  const started = timestamp(startedAt);
  if (started === undefined) return null;
  const ended = endedAt === undefined ? undefined : timestamp(endedAt);
  if (endedAt !== undefined && ended === undefined) return null;
  if (exitCode !== undefined && exitCode !== null && !(typeof exitCode === "number" && Number.isInteger(exitCode) && Math.abs(exitCode) < 2 ** 31)) {
    return null;
  }
  return {
    id,
    // Trimmed further in the book; this only bounds what crosses to the DO.
    command: command.slice(0, 4096),
    startedAt: started,
    ...(ended !== undefined ? { endedAt: ended } : {}),
    ...(exitCode !== undefined ? { exitCode: exitCode as number | null } : {})
  };
};

const parsePorts = (value: unknown): SandboxPort[] | undefined | null => {
  if (value === undefined) return undefined;
  if (!Array.isArray(value) || value.length > 32) return null;
  const out: SandboxPort[] = [];
  for (const item of value) {
    if (!isObject(item) || !isPort(item.port) || typeof item.url !== "string" || item.url.length > 512) return null;
    out.push({ port: item.port, url: item.url });
  }
  return out;
};

const isPort = (value: unknown): value is number => typeof value === "number" && Number.isInteger(value) && value >= 1 && value <= 65_535;

const reply = <T>(result: BookResult<T>, empty = false): Response => {
  if (!result.ok) return jsonError(result.status, result.error, result.message, result.details);
  return empty || result.value === undefined || result.value === null ? new Response(null, { status: 204 }) : json(result.value);
};

const rpc = async <T>(run: () => Promise<BookResult<T>>, empty = false): Promise<Response> => {
  try {
    return reply(await run(), empty);
  } catch (e) {
    console.error("cloud sandbox rpc failed", String(e));
    return jsonError(503, "unavailable", "Cloud is temporarily unavailable; try again.");
  }
};

/** `/cloud/{org}/sandboxes…`; `rest` starts at `sandboxes`. */
export const sandboxRoute = async (
  request: Request,
  env: SandboxEnv,
  auth: Verified,
  orgId: string,
  rest: string[]
): Promise<Response> => {
  let caller: SandboxCaller;
  if (auth.kind === "user") caller = { orgId, userId: auth.userId };
  else if (auth.kind === "runner" && auth.scope === "sandbox" && auth.deviceId) caller = { orgId, userId: auth.userId, host: auth.deviceId };
  else return jsonError(403, "forbidden", "Only a person or a Cloud computer's sandbox token manages Cloud sandboxes.");
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) return jsonError(503, "unavailable", "Cloud is not available on this server.");
  const stub = ns.get(ns.idFromName(cloudAccountName(orgId, auth.userId)));
  const releasesUrl = releasesUrlFor(env, request.url);

  if (rest.length === 1 && request.method === "GET") return rpc(() => stub.cloudSandboxes(caller));
  if (rest.length === 1 && request.method === "POST") {
    if (!env.CLOUD_SANDBOX) return jsonError(503, "unavailable", "Cloud sandboxes aren't set up on this server.");
    if (!isEdgeOrigin(releasesUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_RELEASES_URL.");
    const body = await readJsonBody(request, MAX_BODY);
    if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
    const { key, sessionId, hostDeviceId } = body;
    if (typeof key !== "string" || !SANDBOX_KEY_RE.test(key)) return jsonError(400, "bad_request", "key: 1–128 of A–Z a–z 0–9 _ . : -");
    if (typeof sessionId !== "string" || !SANDBOX_KEY_RE.test(sessionId)) return jsonError(400, "bad_request", "Bad sessionId.");
    if (typeof hostDeviceId !== "string" || !ID_RE.test(hostDeviceId)) return jsonError(400, "bad_request", "Bad hostDeviceId.");
    const sessionTitle = text(body.sessionTitle, MAX_TITLE);
    const hostName = text(body.hostName, MAX_HOST_NAME);
    const needs = parseNeeds(body.needs);
    const machine = parseMachine(body.machine);
    if (sessionTitle === null) return jsonError(400, "bad_request", "Bad sessionTitle.");
    if (hostName === null) return jsonError(400, "bad_request", "Bad hostName.");
    const { name } = body;
    if (name !== undefined && !(typeof name === "string" && SANDBOX_NAME_RE.test(name))) {
      return jsonError(400, "bad_request", "name: 1–24 of a–z 0–9 -, starting with a letter or digit.");
    }
    if (needs === null) return jsonError(400, "bad_request", "needs: {vcpu?: number > 0, memoryGb?: number > 0, gpu?: boolean}.");
    if (machine === null) return jsonError(400, "bad_request", `machine must be one of ${SANDBOX_MACHINES.join(", ")}.`);
    return rpc(() =>
      stub.createCloudSandbox(
        caller,
        {
          key,
          sessionId,
          hostDeviceId,
          ...(sessionTitle ? { sessionTitle } : {}),
          ...(name ? { name } : {}),
          ...(hostName ? { hostName } : {}),
          ...(needs ? { needs } : {}),
          ...(machine ? { machine } : {})
        },
        releasesUrl
      )
    );
  }

  const id = rest[1];
  if (!id || !SANDBOX_ID_RE.test(id)) return jsonError(404, "not_found", "Not found.");
  if (rest.length === 2 && request.method === "DELETE") return rpc(() => stub.cloudSandboxAction(caller, id, "delete"), true);
  if (rest.length !== 3 || request.method !== "POST") return jsonError(404, "not_found", "Not found.");
  switch (rest[2]) {
    case "start":
      if (!isEdgeOrigin(releasesUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_RELEASES_URL.");
      return rpc(() => stub.cloudSandboxAction(caller, id, "start", releasesUrl));
    case "stop":
      return rpc(() => stub.cloudSandboxAction(caller, id, "stop"));
    case "resize": {
      if (!isEdgeOrigin(releasesUrl)) return jsonError(500, "misconfigured", "Bad CLOUD_RELEASES_URL.");
      const body = await readJsonBody(request, MAX_BODY);
      if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
      const needs = parseNeeds(body.needs);
      const machine = parseMachine(body.machine);
      if (needs === null) return jsonError(400, "bad_request", "needs: {vcpu?: number > 0, memoryGb?: number > 0, gpu?: boolean}.");
      if (machine === null) return jsonError(400, "bad_request", `machine must be one of ${SANDBOX_MACHINES.join(", ")}.`);
      if (!needs && !machine) return jsonError(400, "bad_request", "Expected needs or machine.");
      return rpc(() => stub.resizeCloudSandbox(caller, id, { ...(needs ? { needs } : {}), ...(machine ? { machine } : {}) }, releasesUrl));
    }
    case "pair": {
      const body = await readJsonBody(request, 1024);
      const deviceId = isObject(body) ? body.deviceId : undefined;
      if (typeof deviceId !== "string" || !ID_RE.test(deviceId)) return jsonError(400, "bad_request", "Expected {deviceId}.");
      return rpc(() => stub.pairCloudSandbox(caller, id, deviceId));
    }
    case "activity": {
      const body = await readJsonBody(request, MAX_BODY);
      if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
      const run = parseRun(body.run);
      const sessionTitle = text(body.sessionTitle, MAX_TITLE);
      const ports = parsePorts(body.ports);
      if (run === null) return jsonError(400, "bad_request", "run: {id, command, startedAt, endedAt?, exitCode?}.");
      if (sessionTitle === null) return jsonError(400, "bad_request", "Bad sessionTitle.");
      if (ports === null) return jsonError(400, "bad_request", "ports: [{port, url}].");
      if (body.busy !== undefined && typeof body.busy !== "boolean") return jsonError(400, "bad_request", "busy: boolean.");
      const busy = body.busy as boolean | undefined;
      if (body.alive !== undefined && typeof body.alive !== "boolean") return jsonError(400, "bad_request", "alive: boolean.");
      // Beside news of the sandbox it says nothing more.
      const alive = body.alive === true && !run && !ports && busy === undefined;
      return rpc(
        () =>
          stub.cloudSandboxActivity(caller, id, {
            ...(run ? { run } : {}),
            ...(sessionTitle !== undefined ? { sessionTitle } : {}),
            ...(ports ? { ports } : {}),
            ...(busy !== undefined ? { busy } : {}),
            ...(alive ? { alive } : {})
          }),
        true
      );
    }
    case "port": {
      const body = await readJsonBody(request, 1024);
      const port = isObject(body) ? body.port : undefined;
      if (!isPort(port)) return jsonError(400, "bad_request", "Expected {port: 1–65535}.");
      return rpc(() => stub.cloudSandboxPort(caller, id, port));
    }
    case "screen": {
      const body = await readJsonBody(request, 1024);
      const view = isObject(body) ? body.view : undefined;
      const theme = isObject(body) && body.theme !== undefined ? body.theme : "dark";
      if (typeof view !== "string" || !(SCREEN_VIEWS as readonly string[]).includes(view)) {
        return jsonError(400, "bad_request", `view must be one of ${SCREEN_VIEWS.join(", ")}.`);
      }
      if (typeof theme !== "string" || !(SCREEN_THEMES as readonly string[]).includes(theme)) {
        return jsonError(400, "bad_request", `theme must be one of ${SCREEN_THEMES.join(", ")}.`);
      }
      return rpc(() => stub.screenCloudSandbox(caller, id, view as ScreenView, theme as ScreenTheme));
    }
    default:
      return jsonError(404, "not_found", "Not found.");
  }
};
