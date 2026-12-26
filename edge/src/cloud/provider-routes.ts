/**
 * HTTP surface of a person's cloud providers (docs/design/cloud-providers.md
 * §3, §6):
 *
 *   GET    /cloud/{org}/providers                       what there is, what is connected
 *   PUT    /cloud/{org}/providers/{provider}            {key}: connect with a key
 *   POST   /cloud/{org}/providers/{provider}/connect    {returnTo?}: start a browser sign-in
 *   GET    /cloud/{org}/providers/flows/{flowId}        how it is going (the app polls)
 *   POST   /cloud/{org}/providers/default               {use, connectionId}
 *   DELETE /cloud/{org}/providers/{provider}[?forget=1]
 *   GET    /cloud/oauth/{provider}/callback             pre-bearer: the page asking to confirm
 *   POST   /cloud/oauth/{provider}/callback             pre-bearer: its Connect button
 *
 * Only a person's bearer passes the first six. The callback has none: the
 * provider sends a browser there that may not be signed in to Halterio, or be
 * signed in as someone else. So it links nothing by itself. It shows whose
 * Halterio account asked, and only that page's button (a one-time token the
 * vault binds to this code) exchanges the code: a link sent to someone else
 * can't quietly tie their provider account to the sender's Halterio.
 */
import type { ComputeFlowResult, ComputeProviderId, VaultCaller, VaultResult } from "../../vault/src/api";
import type { Verified } from "../auth";
import { escapeHtml } from "../auth-routes";
import type { Env } from "../env";
import { json, jsonError, readBody, readJsonBody } from "../http";
import { userEmail } from "../workos";
import type { CloudResult } from "./cloud-account";
import { cloudAccountName } from "./policy";
import { isOffered, providerDefinition, providerName } from "./providers";

type ProviderRouteEnv = Pick<Env, "CLOUD_ACCOUNTS" | "CLOUD_EDGE_URL" | "CLOUD_RETURN_ORIGINS" | "VAULT" | "WORKOS_API_KEY" | "AUTH_MODE">;

const ID_RE = /^[A-Za-z0-9_-]{1,128}$/;
/** A key goes into a header: one word of visible ASCII. */
const KEY_RE = /^[\x21-\x7e]{1,4096}$/;
const MAX_BODY = 8 * 1024;
const MAX_CODE = 2_048;

const isObject = (value: unknown): value is Record<string, unknown> =>
  typeof value === "object" && value !== null && !Array.isArray(value);

const unavailable = () => jsonError(503, "unavailable", "Cloud is not available on this server.");
const tryAgain = () => jsonError(503, "unavailable", "Cloud is temporarily unavailable; try again.");
const notFound = () => jsonError(404, "not_found", "Not found.");

const accountStub = (ns: NonNullable<Env["CLOUD_ACCOUNTS"]>, orgId: string, userId: string) =>
  ns.get(ns.idFromName(cloudAccountName(orgId, userId)));

const rpc = async <T>(run: () => Promise<CloudResult<T> | VaultResult<T>>): Promise<Response> => {
  try {
    const result = await run();
    if (result.ok) return json(result.value);
    return jsonError(result.status, result.error, result.message, "details" in result ? result.details : undefined);
  } catch (e) {
    console.error("cloud provider rpc failed", String(e));
    return tryAgain();
  }
};

/**
 * Where a sign-in may send the browser when it is done: a plain page (no
 * query, fragment or user) on a `CLOUD_RETURN_ORIGINS` origin.
 */
export const allowedReturn = (env: Pick<Env, "CLOUD_RETURN_ORIGINS">, returnTo: unknown): string | undefined => {
  if (typeof returnTo !== "string" || returnTo.length > 256) return undefined;
  let target: URL;
  try {
    target = new URL(returnTo);
  } catch {
    return undefined;
  }
  const allowed = new Set((env.CLOUD_RETURN_ORIGINS ?? "").split(/[\s,]+/).filter(Boolean));
  if (!allowed.has(target.origin) || target.search || target.hash || target.username || target.password) return undefined;
  return `${target.origin}${target.pathname}`;
};

/** What the confirm page calls the Halterio account. Undefined: it can't be
 * named, so no sign-in starts. */
const accountName = async (env: ProviderRouteEnv, userId: string): Promise<string | undefined> => {
  if (!env.WORKOS_API_KEY) return env.AUTH_MODE === "dev" ? userId : undefined;
  try {
    return await userEmail(env.WORKOS_API_KEY, userId);
  } catch (e) {
    console.error("cloud provider sign-in: no name for the account", String(e));
    return undefined;
  }
};

/** `/cloud/{org}/providers…`; `rest` starts at `providers`. */
export const providerRoute = async (
  request: Request,
  env: ProviderRouteEnv,
  auth: Verified,
  orgId: string,
  rest: string[],
  url: URL
): Promise<Response> => {
  if (auth.kind !== "user") return jsonError(403, "forbidden", "Only a person manages cloud providers.");
  const ns = env.CLOUD_ACCOUNTS;
  if (!ns) return unavailable();
  const caller = { orgId, userId: auth.userId };
  const stub = accountStub(ns, orgId, auth.userId);
  const { method } = request;

  if (rest.length === 1) return method === "GET" ? rpc(() => stub.cloudProviders(caller)) : notFound();

  if (rest.length === 2 && rest[1] === "default" && method === "POST") {
    const body = await readJsonBody(request, MAX_BODY);
    if (!isObject(body) || (body.use !== "computers" && body.use !== "sandboxes") || typeof body.connectionId !== "string" || !ID_RE.test(body.connectionId)) {
      return jsonError(400, "bad_request", "Expected {use: computers | sandboxes, connectionId}.");
    }
    const { use, connectionId } = body;
    return rpc(() => stub.setDefaultProvider(caller, use, connectionId));
  }

  if (rest.length === 3 && rest[1] === "flows" && method === "GET") {
    const flowId = rest[2]!;
    if (!env.VAULT) return unavailable();
    if (!ID_RE.test(flowId)) return notFound();
    return rpc(() => env.VAULT!.computeFlow(vaultCaller(caller), flowId));
  }

  const provider = providerDefinition(rest[1]!)?.info.id;
  if (!provider) return jsonError(404, "unknown_provider", "No such cloud provider.");

  if (rest.length === 2 && method === "PUT") {
    const body = await readJsonBody(request, MAX_BODY);
    const key = isObject(body) && typeof body.key === "string" ? body.key.trim() : undefined;
    if (!key || !KEY_RE.test(key)) return jsonError(400, "bad_request", "Expected {key}: one key, without spaces.");
    return rpc(() => stub.connectProviderKey(caller, provider, key));
  }

  if (rest.length === 2 && method === "DELETE") {
    const forget = url.searchParams.get("forget") === "1";
    return rpc(() => stub.disconnectProvider(caller, provider, forget));
  }

  if (rest.length === 3 && rest[2] === "connect" && method === "POST") {
    if (!isOffered(env, provider)) {
      // Withdrawn: whoever has machines there can still connect it again.
      const mine = await stub.mayConnectProvider(caller, provider).catch(() => undefined);
      if (mine === undefined) return tryAgain();
      if (!mine) return jsonError(404, "unknown_provider", "No such cloud provider.");
    }
    const vault = env.VAULT;
    if (!vault) return unavailable();
    const raw = await readJsonBody(request, MAX_BODY);
    const body = raw === undefined || raw === null ? {} : raw;
    if (!isObject(body)) return jsonError(400, "bad_request", "Body must be a JSON object.");
    const returnTo = body.returnTo === undefined ? undefined : allowedReturn(env, body.returnTo);
    if (body.returnTo !== undefined && !returnTo) return jsonError(400, "bad_request", "returnTo isn’t an allowed page.");
    const who = await accountName(env, auth.userId);
    if (!who) return tryAgain();
    const redirectUri = `${env.CLOUD_EDGE_URL ?? url.origin}/cloud/oauth/${provider}/callback`;
    return rpc(() => vault.startComputeFlow(vaultCaller(caller), provider, { redirectUri, who, ...(returnTo ? { returnTo } : {}) }));
  }
  return notFound();
};

const vaultCaller = (caller: { readonly orgId: string; readonly userId: string }): VaultCaller => ({ ...caller, kind: "user" });

// ── the browser's way back (pre-bearer) ─────────────────────────────────────

const RETRY = "Go back to Halterio and start again.";

/** `/cloud/oauth/{provider}/callback`; undefined for any other path. */
export const handleProviderCallback = async (request: Request, env: ProviderRouteEnv, url: URL): Promise<Response | undefined> => {
  const [root, oauth, id, callback, ...more] = url.pathname.split("/").filter(Boolean);
  if (root !== "cloud" || oauth !== "oauth") return undefined;
  const provider = id === undefined ? undefined : providerDefinition(id)?.info.id;
  if (!provider || callback !== "callback" || more.length > 0) return notFound();
  if (request.method !== "GET" && request.method !== "POST") return jsonError(405, "method_not_allowed", "GET or POST only.");
  if (!env.VAULT || !env.CLOUD_ACCOUNTS) return unavailable();
  try {
    return request.method === "GET" ? await askToConnect(env.VAULT, provider, url) : await connect(request, env, env.VAULT, env.CLOUD_ACCOUNTS, provider);
  } catch (e) {
    console.error("cloud provider callback failed", provider, String(e));
    return messagePage("Couldn’t connect", `Something went wrong. ${RETRY}`, 503);
  }
};

const askToConnect = async (vault: NonNullable<Env["VAULT"]>, provider: ComputeProviderId, url: URL): Promise<Response> => {
  const name = providerName(provider);
  const state = url.searchParams.get("state") ?? "";
  const code = url.searchParams.get("code") ?? "";
  if (url.searchParams.has("error")) {
    const denied = url.searchParams.get("error") === "access_denied";
    const why = denied ? `You didn’t let Halterio into your ${name} account.` : `${name} didn’t finish the sign-in.`;
    // Only the flow's own `state` ends it; a made-up one changes nothing.
    await vault.settleComputeFlow({ provider, state, error: why });
    return messagePage("Not connected", `${why} You can close this page.`, 400);
  }
  if (!code || code.length > MAX_CODE) return messagePage("Couldn’t connect", `${name} sent no sign-in code. ${RETRY}`, 400);
  const asked = await vault.describeComputeFlow({ provider, state, code });
  if (!asked.ok) return messagePage("Couldn’t connect", asked.message, 400);
  const field = (key: string, value: string) => `<input type="hidden" name="${key}" value="${escapeHtml(value)}">`;
  return page(
    `Connect ${name}`,
    `<h1>Connect ${escapeHtml(name)} to Halterio?</h1>
<p>The Halterio account <strong>${escapeHtml(asked.value.who)}</strong> will make, use and delete machines in your ${escapeHtml(name)} account. ${escapeHtml(name)} bills you for them.</p>
<p>If that isn’t your Halterio account, close this page.</p>
<form method="post">${field("state", state)}${field("code", code)}${field("confirm", asked.value.confirm)}<button>Connect</button></form>`
  );
};

const connect = async (
  request: Request,
  env: ProviderRouteEnv,
  vault: NonNullable<Env["VAULT"]>,
  accounts: NonNullable<Env["CLOUD_ACCOUNTS"]>,
  provider: ComputeProviderId
): Promise<Response> => {
  const name = providerName(provider);
  const failed = (message: string, status = 400) => messagePage("Couldn’t connect", message, status);
  // The confirm token is the proof; a form on another site has no business
  // here at all.
  const from = request.headers.get("sec-fetch-site");
  if (from !== null && from !== "same-origin") return failed(RETRY, 403);
  const form = await readForm(request);
  const [state, code, confirm] = [form?.get("state"), form?.get("code"), form?.get("confirm")];
  if (!state || !code || !confirm) return failed(RETRY);
  const finished = await vault.finishComputeFlow({ provider, state, code, confirm });
  if (!finished.ok) return failed(finished.message);
  const refused = await use(accounts, finished.value);
  await vault.settleComputeFlow({ provider, state, ...(refused ? { error: refused } : {}) });
  if (refused) return failed(refused);
  // Checked again: the list may have changed since the sign-in started.
  const back = finished.value.returnTo === undefined ? undefined : allowedReturn(env, finished.value.returnTo);
  return messagePage(`${name} is connected`, back ? "Going back to Halterio…" : "You can close this page and go back to Halterio.", 200, back);
};

/** Hand the new credential to its account. Why not, in a sentence. */
const use = async (accounts: NonNullable<Env["CLOUD_ACCOUNTS"]>, flow: ComputeFlowResult): Promise<string | undefined> => {
  const { orgId, userId, provider, credentialId, missing } = flow;
  try {
    const result = await accountStub(accounts, orgId, userId).connectProviderBrowser({ orgId, userId }, provider, credentialId, missing);
    return result.ok ? undefined : result.message;
  } catch (e) {
    // The vault deletes a credential nobody took up.
    console.error("cloud provider: connecting failed", provider, String(e));
    return `Halterio couldn’t connect ${providerName(provider)}. Try again.`;
  }
};

const readForm = async (request: Request): Promise<URLSearchParams | undefined> => {
  if (!(request.headers.get("content-type") ?? "").startsWith("application/x-www-form-urlencoded")) return undefined;
  const body = await readBody(request, MAX_BODY);
  return body && new URLSearchParams(new TextDecoder().decode(body));
};

/**
 * `GET /dev/cloud/fake-oauth` (AUTH_MODE=dev only): what a provider's own
 * sign-in page is for the fake one. The code it sends back is the account's
 * name.
 */
export const fakeSignInPage = (env: Pick<Env, "CLOUD_EDGE_URL">, url: URL): Response => {
  const state = url.searchParams.get("state") ?? "";
  const redirect = url.searchParams.get("redirect_uri") ?? "";
  if (redirect !== `${env.CLOUD_EDGE_URL ?? url.origin}/cloud/oauth/fake/callback`) return messagePage("Couldn’t sign in", "That isn’t this server’s callback.", 400);
  const deny = `${redirect}?${new URLSearchParams({ error: "access_denied", state })}`;
  return page(
    "Fake sign-in",
    `<h1>Sign in to Fake</h1>
<p>Any name is an account. “nobilling” has no card.</p>
<form method="get" action="${escapeHtml(redirect)}"><input type="hidden" name="state" value="${escapeHtml(state)}"><input name="code" value="ada" aria-label="Account" pattern="[A-Za-z0-9\\-]{1,40}" required><button>Allow</button></form>
<p><a href="${escapeHtml(deny)}">Don’t allow</a></p>`
  );
};

const messagePage = (title: string, message: string, status: number, back?: string): Response =>
  page(
    title,
    `<h1>${escapeHtml(title)}</h1><p>${escapeHtml(message)}</p>${back ? `<p><a href="${escapeHtml(back)}">Back to Halterio</a></p>` : ""}`,
    status,
    back ? `<meta http-equiv="refresh" content="1;url=${escapeHtml(back)}">` : ""
  );

/** `body` is HTML: every value in it is escaped where it goes in. */
const page = (title: string, body: string, status = 200, head = ""): Response =>
  new Response(
    `<!doctype html><html lang="en"><head><meta charset="utf-8"><meta name="viewport" content="width=device-width,initial-scale=1"><meta name="robots" content="noindex">${head}<title>${escapeHtml(title)} · Halterio</title>
<style>:root{color-scheme:light dark}body{margin:0;min-height:100vh;display:grid;place-items:center;font:15px/1.5 -apple-system,BlinkMacSystemFont,"Inter",system-ui,sans-serif;background:#0d0d0f;color:#ededef}
main{max-width:400px;padding:36px 32px;border:1px solid #27272a;border-radius:14px;background:#161618;text-align:center;overflow-wrap:anywhere}
h1{margin:0 0 10px;font-size:19px;font-weight:600}p{margin:10px 0 0;color:#a1a1aa}strong{color:#ededef;font-weight:600}a{color:inherit}
form{margin:22px 0 0}button,input{font:inherit;padding:8px 18px;border-radius:8px;border:1px solid #3f3f46}button{border-color:transparent;background:#ededef;color:#161618;font-weight:500;cursor:pointer}input{margin-right:8px;background:transparent;color:inherit}
@media (prefers-color-scheme:light){body{background:#f7f7f8;color:#18181b}main{background:#fff;border-color:#e4e4e7}p{color:#52525b}strong{color:#18181b}button{background:#18181b;color:#fff}input{border-color:#d4d4d8}}</style></head>
<body><main>${body}</main></body></html>`,
    {
      status,
      headers: {
        "content-type": "text/html; charset=utf-8",
        "cache-control": "no-store",
        // The address has the sign-in's code and state in it.
        "referrer-policy": "same-origin",
        "content-security-policy": "default-src 'none'; style-src 'unsafe-inline'; form-action 'self'; base-uri 'none'; frame-ancestors 'none'",
        "x-frame-options": "DENY",
        "x-content-type-options": "nosniff"
      }
    }
  );
