// End-to-end proof against the local rig (scripts/web/dev-rig.sh): sign in through the
// app server in dev mode, fetch /api/token, open the registry socket on the rig's edge
// with that token, and call the edge through the proxy.
//
//   scripts/web/dev-rig.sh start
//   eval "$(scripts/web/dev-rig.sh env)"     # this rig's edge and app URLs
//   cd apps/web && bun run build
//   AUTH_MODE=dev DEV_BEARER=rig-user@rig-org EDGE_URL=$HALTERIO_RIG_EDGE_URL \
//     SITE_URL=$HALTERIO_RIG_APP_URL PORT=${HALTERIO_RIG_APP_URL##*:} bun server/main.ts &
//   bun server/test/rig-proof.ts
//
// The app server's URL: the first argument, else HALTERIO_RIG_APP_URL, else what
// `dev-rig.sh env` prints (scripts/web/rig.local.env sets it per machine). The proof fails
// when that server talks to another edge than this rig's.
//
// Exits 0 only when every step held.

import { dirname, resolve } from "node:path";
import { fileURLToPath } from "node:url";

const RIG_SCRIPT = resolve(dirname(fileURLToPath(import.meta.url)), "../../../../scripts/web/dev-rig.sh");
const rigEnv = (name: string): string | undefined => {
  if (process.env[name]) return process.env[name];
  const run = Bun.spawnSync(["bash", RIG_SCRIPT, "env"], { stdout: "pipe", stderr: "pipe" });
  return new RegExp(`${name}='([^']+)'`).exec(run.stdout.toString())?.[1];
};

// No hard-coded fallback: a private rig must never be checked against the default rig's app.
const siteArg = process.argv[2] ?? rigEnv("HALTERIO_RIG_APP_URL");
if (!siteArg) {
  console.error("FAIL couldn’t read HALTERIO_RIG_APP_URL from `scripts/web/dev-rig.sh env`; pass the app server’s URL as the first argument");
  process.exit(1);
}
const site = siteArg.replace(/\/+$/, "");
const rigEdge = rigEnv("HALTERIO_RIG_EDGE_URL")?.replace(/\/+$/, "");
console.log(`app server ${site}; rig edge ${rigEdge ?? "unknown"}`);
const APP = { "x-halterio-app": "1" };
let cookie = "";
let failed = 0;

const step = (name: string, ok: boolean, detail: unknown) => {
  if (!ok) failed++;
  console.log(`${ok ? "ok  " : "FAIL"} ${name}: ${typeof detail === "string" ? detail : JSON.stringify(detail)}`);
};

const call = async (path: string, init: RequestInit = {}) => {
  const res = await fetch(`${site}${path}`, { ...init, redirect: "manual", headers: { ...(cookie ? { cookie } : {}), ...(init.headers as Record<string, string> | undefined) } });
  for (const c of res.headers.getSetCookie()) {
    const pair = c.split(";")[0]!;
    if (pair.startsWith("halterio_app=")) cookie = c.includes("Max-Age=0") ? "" : pair;
  }
  return res;
};

const health = await call("/healthz");
step("GET /healthz", health.status === 200, `${health.status} ${await health.text()}`);

const before = await call("/api/session", { headers: APP });
step("GET /api/session (signed out)", before.status === 200, await before.json());

const signIn = await call("/auth/sign-in?next=/s/proof");
step("GET /auth/sign-in?next=/s/proof", signIn.status === 303 && signIn.headers.get("location") === "/s/proof" && cookie !== "", `${signIn.status} → ${signIn.headers.get("location")}, session cookie ${cookie ? `set (${cookie.length} bytes)` : "missing"}`);

const session = (await (await call("/api/session", { headers: APP })).json()) as { signedIn: boolean; org?: { id: string }; authMode?: string };
step("GET /api/session (signed in)", session.signedIn === true && session.authMode === "dev", session);

const noHeader = await call("/api/token");
step("GET /api/token without x-halterio-app", noHeader.status === 403, `${noHeader.status} ${await noHeader.text()}`);

const tokenRes = await call("/api/token", { headers: APP });
const token = (await tokenRes.json()) as { accessToken: string; expiresAt: number; edgeHttp: string; edgeWs: string; user: { id: string }; org: { id: string; name: string } };
step("GET /api/token", tokenRes.status === 200 && typeof token.accessToken === "string", { ...token, expiresInS: Math.round((token.expiresAt - Date.now()) / 1000) });
step("the app server talks to this rig's edge", rigEdge === undefined || token.edgeHttp?.replace(/\/+$/, "") === rigEdge, { server: token.edgeHttp, rig: rigEdge });

// The registry socket, dialed the way the browser will: straight to the edge, token in the URL.
interface Row {
  kind: string;
  id: string;
  deleted?: boolean;
  fields: Record<string, unknown>;
}
const wsUrl = `${token.edgeWs}/registry/${encodeURIComponent(token.org.id)}/ws?token=${encodeURIComponent(token.accessToken)}&device=web-server-proof`;
const state = await new Promise<{ t: string; seq: number; full: boolean; rows: Row[]; presence: Record<string, number> }>((resolve, reject) => {
  const ws = new WebSocket(wsUrl);
  const timer = setTimeout(() => {
    ws.close();
    reject(new Error("no state frame within 10 s"));
  }, 10_000);
  ws.onopen = () => ws.send(JSON.stringify({ t: "hello", cursor: null, device: "web-server-proof" }));
  ws.onmessage = (event) => {
    if (typeof event.data !== "string" || event.data === "pong") return;
    const frame = JSON.parse(event.data) as { t: string };
    if (frame.t !== "state") return;
    clearTimeout(timer);
    ws.close();
    resolve(frame as never);
  };
  ws.onerror = () => {
    clearTimeout(timer);
    reject(new Error(`the registry socket failed: ${wsUrl.replace(/token=[^&]+/, "token=…")}`));
  };
}).catch((err: Error) => {
  step("registry socket", false, err.message);
  return undefined;
});

let deviceId: string | undefined;
if (state) {
  const kinds: Record<string, number> = {};
  for (const row of state.rows) kinds[row.kind] = (kinds[row.kind] ?? 0) + 1;
  const devices = state.rows.filter((r) => r.kind === "devices" && !r.deleted);
  deviceId = devices[0]?.id;
  step("registry socket", state.full === true && devices.length > 0, {
    url: wsUrl.replace(/token=[^&]+/, `token=${encodeURIComponent(token.accessToken)}`),
    frame: { t: state.t, seq: state.seq, full: state.full },
    rows: kinds,
    devices: devices.map((d) => ({ id: d.id, name: d.fields.name, platform: d.fields.platform, version: d.fields.version })),
    presence: Object.keys(state.presence).length,
  });
}

// The proxy, against the real edge code.
if (deviceId) {
  const status = await call(`/api/edge/device/${deviceId}/status`, { headers: APP });
  const body = (await status.json()) as { hostConnected?: boolean };
  step(`GET /api/edge/device/${deviceId}/status`, status.status === 200 && body.hostConnected === true, body);
}
const cloud = await call(`/api/edge/cloud/${token.org.id}`, { headers: APP });
step(`GET /api/edge/cloud/${token.org.id}`, cloud.status === 200, `${cloud.status} ${(await cloud.text()).slice(0, 200)}`);
const wrongOrg = await call("/api/edge/cloud/another-org", { headers: APP });
step("GET /api/edge/cloud/another-org", wrongOrg.status === 403, `${wrongOrg.status} ${await wrongOrg.text()}`);
const offList = await call(`/api/edge/registry/${token.org.id}/rows`, { headers: APP });
step(`GET /api/edge/registry/${token.org.id}/rows`, offList.status === 404, `${offList.status} ${await offList.text()}`);
const nudge = await call(`/api/edge/device/${deviceId ?? "none"}/nudge`, { method: "POST", headers: { ...APP, origin: site, "content-type": "application/json" }, body: JSON.stringify({ chatId: "00000000-0000-4000-8000-000000000000" }) });
step("POST /api/edge/device/{id}/nudge", nudge.status === 200, `${nudge.status} ${await nudge.text()}`);
const evil = await call(`/api/edge/device/${deviceId ?? "none"}/nudge`, { method: "POST", headers: { ...APP, origin: "https://evil.example", "content-type": "application/json" }, body: "{}" });
step("POST nudge from another origin", evil.status === 403, `${evil.status} ${await evil.text()}`);

const shell = await call("/s/proof");
step("GET /s/proof (app shell)", shell.status === 200 && (shell.headers.get("content-security-policy") ?? "").includes(token.edgeWs), { status: shell.status, cache: shell.headers.get("cache-control"), csp: shell.headers.get("content-security-policy") });

const out = await call("/auth/sign-out", { method: "POST", headers: { ...APP, origin: site } });
const after = (await (await call("/api/session", { headers: APP })).json()) as { signedIn: boolean };
step("POST /auth/sign-out", out.status === 204 && after.signedIn === false && cookie === "", `${out.status}, then /api/session → ${JSON.stringify(after)}`);

console.log(failed ? `${failed} step(s) failed` : "all steps held");
process.exit(failed ? 1 : 0);
