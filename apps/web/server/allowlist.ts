// The edge routes a signed-in page may call through /api/edge/*. Everything else on the
// edge stays unreachable. A route is matched on its decoded segments and the forwarded
// path is rebuilt from the matched segments, never copied from the request.

import { isLocalOrigin } from "./config";

type Segment = "{org}" | "{id}" | "{cc}" | "{sb}" | "{cloud}" | "{provider}" | (string & {});

interface Route {
  readonly methods: readonly string[];
  readonly segments: readonly Segment[];
  /** Query parameters forwarded to the edge; all others are dropped. */
  readonly query: readonly string[];
  /** A cloud provider's sign-in: the body's `returnTo` is ours, and the answered page is checked. */
  readonly signIn: boolean;
  /** Publishing this browser to the account's devices: the body may only name a browser. */
  readonly publishes: boolean;
}

const ID = /^[A-Za-z0-9_-]{1,128}$/;
const CC = /^cc-[0-9a-f-]{36}$/;
/** A Cloud sandbox's id (edge/src/cloud/sandboxes.ts `SANDBOX_ID_RE`). */
const SB = /^sb-[0-9a-f-]{36}$/;
/** The vault's credentials. */
const PROVIDERS = new Set(["github", "anthropic-key", "openai-key"]);
/** A cloud provider's id. The edge knows which it offers; these two words are routes beside it. */
const CLOUD = /^(?!(?:default|flows)$)[a-z][a-z0-9-]{1,31}$/;

const route = (methods: string, path: string, opts: { query?: string[]; signIn?: boolean; publishes?: boolean } = {}): Route => ({
  methods: methods.split(" "),
  segments: path.split("/").filter(Boolean),
  query: opts.query ?? [],
  signIn: opts.signIn ?? false,
  publishes: opts.publishes ?? false,
});

export const ROUTES: readonly Route[] = [
  // Cloud (edge/src/cloud/routes.ts)
  route("GET DELETE", "/cloud/{org}"),
  route("POST", "/cloud/{org}/enable"),
  route("GET", "/cloud/{org}/models"),
  // Cloud providers. PUT carries the person's API key: passed through, never logged.
  route("GET", "/cloud/{org}/providers"),
  route("POST", "/cloud/{org}/providers/default"),
  route("GET", "/cloud/{org}/providers/flows/{id}"),
  route("PUT DELETE", "/cloud/{org}/providers/{cloud}", { query: ["forget"] }),
  route("POST", "/cloud/{org}/providers/{cloud}/connect", { signIn: true }),
  // How the person's agents use Cloud: their own setting.
  route("PUT", "/cloud/{org}/use"),
  route("GET POST", "/cloud/{org}/sessions"),
  route("DELETE", "/cloud/{org}/sessions/{id}"),
  route("POST", "/cloud/{org}/sessions/{id}/wake"),
  route("POST", "/cloud/{org}/sessions/{id}/sleep"),
  route("POST", "/cloud/{org}/sessions/{id}/retry"),
  route("GET POST", "/cloud/{org}/computers"),
  route("DELETE", "/cloud/{org}/computers/{cc}"),
  route("POST", "/cloud/{org}/computers/{cc}/pair"),
  route("POST", "/cloud/{org}/computers/{cc}/start"),
  route("POST", "/cloud/{org}/computers/{cc}/stop"),
  route("POST", "/cloud/{org}/computers/{cc}/update"),
  // A page that plays a running computer's screen (Cloud desktop, Cloud browser). Its URL
  // carries a short-lived secret: passed through, never logged.
  route("POST", "/cloud/{org}/computers/{cc}/screen"),
  // An address for the browser that page plays, which takes no paste.
  route("POST", "/cloud/{org}/computers/{cc}/open"),
  // Cloud sandboxes (edge/src/cloud/sandbox-routes.ts): the account's list, and Start, Stop
  // and Delete, which work while the computer that owns one sleeps. Not here on purpose:
  // create, resize, pair, activity and port, which only the sandbox's host engine calls.
  route("GET", "/cloud/{org}/sandboxes"),
  route("DELETE", "/cloud/{org}/sandboxes/{sb}"),
  route("POST", "/cloud/{org}/sandboxes/{sb}/start"),
  route("POST", "/cloud/{org}/sandboxes/{sb}/stop"),
  // Vault (edge/src/vault-routes.ts). Not here on purpose: devices/enroll and grant, which
  // need a device key the browser doesn't have.
  route("GET", "/vault/{org}"),
  route("PUT PATCH DELETE", "/vault/{org}/credentials/{provider}"),
  route("GET", "/vault/{org}/accounts/{provider}"),
  route("POST", "/vault/{org}/accounts/{provider}/active"),
  route("DELETE", "/vault/{org}/accounts/{provider}/{id}"),
  route("POST", "/vault/{org}/devices/{id}/revoke"),
  route("POST", "/vault/{org}/disable"),
  route("GET", "/vault/{org}/github/repos", { query: ["q"] }),
  route("GET", "/vault/{org}/github/branches", { query: ["repo"] }),
  route("POST", "/vault/{org}/github/device"),
  route("POST", "/vault/{org}/github/device/{id}"),
  // The account device directory (edge/src/account-route.ts): this browser publishes its
  // keys, reads the computers' keys for Direct Link, and revokes itself at sign-out. The
  // edge checks each entry's proof and keeps a user's directory to that user.
  // A computer gets more access on the account's computers than a browser does, so this
  // server never publishes one.
  route("GET", "/account/devices", { query: ["device"] }),
  route("POST", "/account/devices", { query: ["device"], publishes: true }),
  route("POST", "/account/devices/{id}/revoke"),
  // Account lock (edge/src/account-lock-routes.ts): approve a waiting device (or this one
  // with the recovery code), turn the lock on or off. Each change is signed by a device
  // key; the edge checks the signature and the lock's rules.
  route("POST", "/account/devices/{id}/approve"),
  route("POST", "/account/lock"),
  // The Halterio bot (edge/src/bot/routes.ts), Settings → Integrations: the account's links,
  // where tasks run and its recent tasks. Not here on purpose: /bot/tasks/pending, ack and
  // events, which only a computer calls.
  route("GET PUT", "/bot/settings"),
  route("GET", "/bot/tasks"),
  route("GET", "/bot/linear/install"),
  route("POST", "/bot/links/github"),
  route("DELETE", "/bot/links/linear"),
  route("DELETE", "/bot/links/github"),
  // A single-use ticket for one WebSocket upgrade (edge/src/tickets.ts), so the access
  // token never goes in a socket URL. Its reply is a secret for 30 s: never logged.
  route("POST", "/ticket"),
  // Devices and sessions. Ownership is enforced by the edge's rooms.
  route("GET", "/device/{id}/status"),
  route("POST", "/device/{id}/nudge"),
  route("GET", "/chat2/{id}/tail"),
];

export type Match =
  | { kind: "allow"; path: string; query: readonly string[]; signIn: boolean; publishes: boolean }
  | { kind: "forbidden" }
  | { kind: "method" }
  | { kind: "notFound" };

const NOT_FOUND: Match = { kind: "notFound" };

/** Segments of the path after `/api/edge`, or undefined when it is not a plain path. */
export const edgeSegments = (rest: string): string[] | undefined => {
  if (!rest.startsWith("/") || rest.length > 1024) return undefined;
  if (rest.includes("//") || rest.includes("\\") || rest.includes("\0") || /%2f|%5c|%00|%2e/i.test(rest)) return undefined;
  const segments: string[] = [];
  for (const raw of rest.slice(1).split("/")) {
    let segment: string;
    try {
      segment = decodeURIComponent(raw);
    } catch {
      return undefined;
    }
    if (!segment || segment === "." || segment === ".." || /[/\\\0]/.test(segment)) return undefined;
    segments.push(segment);
  }
  return segments;
};

const segmentMatches = (pattern: Segment, value: string): boolean => {
  switch (pattern) {
    case "{org}":
    case "{id}":
      return ID.test(value);
    case "{cc}":
      return CC.test(value);
    case "{sb}":
      return SB.test(value);
    case "{cloud}":
      return CLOUD.test(value);
    case "{provider}":
      return PROVIDERS.has(value);
    default:
      return pattern === value;
  }
};

/**
 * Decide a proxied call. `rest` is the request path after `/api/edge` (still
 * percent-encoded); `orgId` the signed-in workspace.
 */
export const matchEdgeRoute = (method: string, rest: string, orgId: string): Match => {
  const segments = edgeSegments(rest);
  if (!segments) return NOT_FOUND;
  let wrongMethod = false;
  for (const candidate of ROUTES) {
    if (candidate.segments.length !== segments.length) continue;
    if (!candidate.segments.every((pattern, i) => segmentMatches(pattern, segments[i]!))) continue;
    // Never another workspace's data, and never a silent substitution.
    const orgAt = candidate.segments.indexOf("{org}");
    if (orgAt >= 0 && segments[orgAt] !== orgId) return { kind: "forbidden" };
    if (!candidate.methods.includes(method)) {
      wrongMethod = true;
      continue;
    }
    return { kind: "allow", path: `/${segments.map(encodeURIComponent).join("/")}`, query: candidate.query, signIn: candidate.signIn, publishes: candidate.publishes };
  }
  return wrongMethod ? { kind: "method" } : NOT_FOUND;
};

/** Whether a publish to the account's devices names a browser (edge/src/account-devices.ts `parsePublish`). */
export const publishesBrowser = (body: string): boolean => {
  try {
    return (JSON.parse(body) as { kind?: unknown } | null)?.kind === "browser";
  } catch {
    return false;
  }
};

/**
 * A provider's sign-in page: https, with no credentials in it. The provider picks the host.
 * An edge on this computer (`edge`, its origin) may also answer with a page on it: its fake
 * provider's.
 */
export const isSignInUrl = (value: unknown, edge: string): value is string => {
  if (typeof value !== "string") return false;
  try {
    const url = new URL(value);
    const local = isLocalOrigin(edge) && isLocalOrigin(url.origin);
    return (url.protocol === "https:" || local) && url.username === "" && url.password === "";
  } catch {
    return false;
  }
};
