# App server (`apps/web/server`)

The Bun server behind app.halterio.com. It signs people in (WorkOS AuthKit through the
edge), keeps the tokens in one encrypted HttpOnly cookie, hands the page a short-lived
access token, proxies a short allowlist of edge HTTP routes (the edge has no CORS),
including the single-use tickets the page dials its WebSockets with (`POST /ticket`), and
serves the Vite build. No dependencies, no build step.

```sh
cd apps/web
bun run build && bun run start          # serve dist/ on PORT (default 3000)
bun run test:server                     # bun test server
bun run typecheck:server
```

## HTTP contract for the client (`src/lib/backend/live`)

All paths are same-origin. Send cookies (`credentials: "same-origin"`, the default).

**Every `/api/*` request must carry the header `x-halterio-app: 1`**, GET included.
Without it the answer is `403 forbidden`. Non-GET requests are also Origin-checked, which
a same-origin `fetch` passes on its own.

Every error from `/api/*` and `/auth/*` is JSON `{"error": "<code>", "message": "<sentence>"}`.
Codes: `signed_out` (401), `no_workspace` (409), `forbidden` (403), `not_a_member` (403),
`bad_request` (400), `not_found` (404), `method_not_allowed` (405), `too_large` (413),
`unreachable` (502), `bad_redirect` (502), `unavailable` (503), `error` (500). Proxied
edge errors pass through with the edge's own status and body.

A `401 signed_out` from any route means: drop every socket and show sign-in. The server
has already cleared the cookie when the session was revoked.

### Sign in: `GET /auth/sign-in?next={path}[&screen=sign-up]`

A top-level navigation (`location.assign`), never `fetch` and never a form.
`next` is a path on this site (default `/`); anything else, and anything under `/auth/` or
`/api/`, becomes `/`. The browser comes back to `next` signed in.

On failure the browser lands on `/?error={code}`:

| `error` | Meaning |
| --- | --- |
| `expired` | The sign-in took over 10 minutes or was started in another browser. |
| `denied` | The person cancelled, or AuthKit reported an error. |
| `signin` | The exchange failed (edge or WorkOS). |
| `unavailable` | Sign-in is not set up on this server. |

The SPA should show a line for these and remove the parameter from the URL.

### Sign out: `POST /auth/sign-out`

With `x-halterio-app: 1` (a `fetch`): `204`, cookie cleared. Without it (a plain form
post): `303 /`. Cross-site: `403`. Signing out when already signed out also answers 204.
It does not revoke the WorkOS session and never touches an engine.

### Who is signed in: `GET /api/session`

Always `200` unless the edge is down in the one branch that needs it (then `502`).
Never refreshes tokens when a workspace is chosen, so it is cheap to call at boot.

```jsonc
// sign-in is not configured on this server
{ "signedIn": false, "signInAvailable": false }
// no cookie, or it expired (30 days after sign-in)
{ "signedIn": false, "signInAvailable": true }
// the session was revoked; the cookie has been cleared
{ "signedIn": false, "signInAvailable": true, "expired": true }
// signed in, workspace chosen                               → AuthState "signedIn"
{ "signedIn": true, "user": { "id": "user_…", "email": "…", "name": "…" },
  "org": { "id": "org_…", "name": "…" },
  "edgeHttp": "https://…", "edgeWs": "wss://…", "authMode": "workos" }
// signed in, no workspace yet (none, or several)             → AuthState "needsWorkspace"
{ "signedIn": true, "user": { … }, "org": null, "orgs": [{ "id": "org_…", "name": "…" }],
  "edgeHttp": "…", "edgeWs": "…", "authMode": "workos" }
```

`user.name` is absent when the account has none. `authMode` is `"workos"` or `"dev"`.

### The access token: `GET /api/token`

```json
{
  "accessToken": "<jwt>",
  "expiresAt": 1762850300000,
  "edgeHttp": "https://api.halterio.com",
  "edgeWs": "wss://api.halterio.com",
  "user": { "id": "user_…", "email": "…", "name": "…" },
  "org": { "id": "org_…", "name": "…" }
}
```

- The token always has at least 120 s left (`expiresAt` is epoch ms, the JWT's `exp`).
- Call it before every WebSocket dial and Direct Link pairing when
  `expiresAt - Date.now() < 60_000`. Parallel calls are safe: the server runs one refresh
  per session and every caller gets the same token.
- Keep the token in memory only. It goes in the socket URL as `?token=` (URL-encoded) and
  nowhere else.
- Dial `{edgeWs}/registry/{org.id}/ws?token=…&device=…` and
  `{edgeWs}/device/{deviceId}/ws?role=client&connId=…&token=…` directly; WebSockets do
  not go through this server.

| Status | `error` | When |
| --- | --- | --- |
| 401 | `signed_out` | No session ("Sign in first."), or the refresh was refused ("Your session ended. Sign in again."; cookie cleared). |
| 409 | `no_workspace` | Signed in, no workspace chosen. |
| 403 | `forbidden` | Missing `x-halterio-app` header. |
| 502 | `unreachable` | The edge is down. The session is kept: retry with backoff. |
| 503 | `unavailable` | Sign-in is not set up on this server. |

### Workspaces

`POST /api/workspace` with a JSON body, one of:

```jsonc
{ "organizationId": "org_…" }   // selectWorkspace: must be one of the person's workspaces
{ "name": "Acme" }              // createWorkspace: 1–80 characters after trimming
```

`200 {"org": {"id": "org_…", "name": "…"}}`. Errors: `400 bad_request` ("Pick a workspace,
or name a new one (1–80 characters)."), `403 not_a_member`, `401`, `502`.

It works both from `needsWorkspace` and to switch later. Afterwards drop every socket,
forget cached registry rows, and call `/api/token` again (the old token belongs to the
old workspace). The choice is remembered for the next sign-in on this browser.

`GET /api/workspaces` → `200 {"orgs": [{"id", "name"}], "current": "org_…" | null}`, for a
workspace switcher. (`/api/session` only lists `orgs` while none is chosen.)

### The edge proxy: `/api/edge/{path}`

Forwards to `{edge}/{path}` with the session's bearer. Only these routes exist; `{org}`
must be the signed-in workspace's id (else `403 forbidden` "Wrong workspace."), `{id}` is
`[A-Za-z0-9_-]{1,128}`, `{cc}` is `cc-` plus a UUID, `{cloud}` is a cloud provider's id
(lower-case letters, digits and `-`; never `default` or `flows`), `{provider}` is `github`,
`anthropic-key` or `openai-key`. Only the listed query parameters are forwarded. Request
bodies are JSON, at most 64 KiB (`413 too_large`). Responses stream through with the
edge's status and `content-type`.

| Method | Path | Query |
| --- | --- | --- |
| GET, DELETE | `/cloud/{org}` | |
| POST | `/cloud/{org}/enable` | |
| GET | `/cloud/{org}/models` | |
| GET | `/cloud/{org}/providers` | |
| PUT, DELETE | `/cloud/{org}/providers/{cloud}` | `forget` |
| POST | `/cloud/{org}/providers/{cloud}/connect` | |
| GET | `/cloud/{org}/providers/flows/{id}` | |
| POST | `/cloud/{org}/providers/default` | |
| PUT | `/cloud/{org}/use` | |
| GET, POST | `/cloud/{org}/sessions` | |
| DELETE | `/cloud/{org}/sessions/{id}` | |
| POST | `/cloud/{org}/sessions/{id}/wake`, `/sleep`, `/retry` | |
| GET, POST | `/cloud/{org}/computers` | |
| DELETE | `/cloud/{org}/computers/{cc}` | |
| POST | `/cloud/{org}/computers/{cc}/pair`, `/start`, `/stop`, `/update` | |
| POST | `/cloud/{org}/computers/{cc}/screen`, `/open` | |
| GET | `/vault/{org}` | |
| PUT, PATCH, DELETE | `/vault/{org}/credentials/{provider}` | |
| GET | `/vault/{org}/accounts/{provider}` | |
| POST | `/vault/{org}/accounts/{provider}/active` | |
| DELETE | `/vault/{org}/accounts/{provider}/{id}` | |
| POST | `/vault/{org}/devices/{id}/revoke` | |
| POST | `/vault/{org}/disable` | |
| GET | `/vault/{org}/github/repos` | `q` |
| GET | `/vault/{org}/github/branches` | `repo` |
| POST | `/vault/{org}/github/device` | |
| POST | `/vault/{org}/github/device/{id}` | |
| GET | `/device/{id}/status` | |
| POST | `/device/{id}/nudge` | |
| GET | `/chat2/{id}/tail` | |
| GET, POST | `/account/devices` | |
| POST | `/account/devices/{id}/revoke` | |
| POST | `/ticket` | |

Anything else is `404 not_found`; a listed path with another method is
`405 method_not_allowed`. Neither reaches the edge.

Cloud providers: for `connect` the server drops any `returnTo` in the body (and sets its own
when `CLOUD_RETURN=1`), and answers `502 bad_redirect` unless the edge's `url` is an https
page without credentials in it (with `EDGE_URL` on localhost, also an http page there: the
local edge's fake provider). Open the `url` in a new tab with no opener. `PUT` carries the
person's API key; like every other body it is passed through and never logged, here or when
the edge can't be reached.

Request and response shapes are the edge's own; see `specs/registry-and-bff.md` §B6.

### Dev mode (the local rig)

`AUTH_MODE=dev` (only with a localhost `SITE_URL`): no WorkOS. `GET /auth/sign-in` signs
in as `DEV_BEARER` (`user@org`) at once, or shows a small form when it is unset. The
client contract is unchanged: `/api/session` answers `authMode: "dev"`, `/api/token`
answers `accessToken: "user@org"` with `expiresAt` an hour ahead and never refreshes.
`POST /api/workspace {organizationId}` switches the org of the bearer; `{name}` is refused.

```sh
scripts/web/dev-rig.sh start
eval "$(scripts/web/dev-rig.sh env)"   # the default rig: edge :27740, app :5190
cd apps/web && bun run build
AUTH_MODE=dev DEV_BEARER=rig-user@rig-org EDGE_URL=$HALTERIO_RIG_EDGE_URL \
  SITE_URL=$HALTERIO_RIG_APP_URL PORT=${HALTERIO_RIG_APP_URL##*:} bun server/main.ts
```

A private rig (`scripts/web/rig.local.env`, see ../README.md) prints its own URLs.

Open the app at exactly `SITE_URL` (`localhost`, not `127.0.0.1`): the Origin check and
the cookie are tied to it.

With Vite: `VITE_DEV_SERVER=http://127.0.0.1:5173` makes this server proxy everything
that is not `/auth` or `/api` to Vite (no CSP then). Or the other way round: run Vite
with `HALTERIO_WEB_SERVER=http://localhost:3000` and set `SITE_URL` to Vite's origin.

## Checks

- `bun run test:server`: tests against a fake edge and AuthKit (`test/fake-edge.ts`):
  the sign-in flow, cookie flags, the refresh race, a revoked session, zero, one and
  several workspaces, the proxy allowlist, dev mode, the CSP, static files.
- `bun server/test/rig-proof.ts [app URL]`: against the local rig, with the server
  started as in "Dev mode" above (the URL defaults to `HALTERIO_RIG_APP_URL` from
  `dev-rig.sh env`; it fails when the server talks to another rig's edge). It signs in, fetches `/api/token`, opens the
  registry socket on the rig's edge with that token, and calls the edge through the proxy.

## Environment

| Variable | Default | Meaning |
| --- | --- | --- |
| `PORT` | `3000` | Listen port. |
| `SITE_URL` | `http://localhost:{PORT}` when `NODE_ENV=development` or `AUTH_MODE=dev`, else `https://app.halterio.com` | The public origin: redirect URI, Origin checks, cookie names. |
| `EDGE_URL` | `https://api.halterio.com` | The edge. The `ws` URL is derived. |
| `WORKOS_CLIENT_ID` | production's | Must be the AuthKit client of that edge. |
| `WORKOS_API_BASE` | `https://api.workos.com` | Tests point it at the fake. |
| `SESSION_SECRET` | none | 32+ random bytes, not the website's. Unset means sign-in is off. A production server (`NODE_ENV=production` or Railway) refuses to start with a shorter one. |
| `AUTH_MODE` | `workos` | `dev` for the local rig; refused unless `SITE_URL` is localhost. |
| `DEV_BEARER` | none | `user@org` to sign in as in dev mode. |
| `CLOUD_RETURN` | off | `1` once the edge lists this origin in `CLOUD_RETURN_ORIGINS`: a cloud provider's sign-in then ends on this app's Computers page. |
| `DIST_DIR` | `./dist` | The Vite build. |
| `VITE_DEV_SERVER` | none | Proxy non-API requests to Vite. |
| `NODE_ENV` | none | `development` turns the static cache off. |

## How it works

- **Cookies.** `__Host-halterio_app` (session, 30 days from sign-in, not sliding),
  `__Host-halterio_app_signin` (pending sign-in, 10 minutes) and `__Host-halterio_app_org`
  (last workspace, one year); without the `__Host-` prefix and `Secure` on http localhost.
  All are `HttpOnly; SameSite=Lax; Path=/`, sealed with AES-256-GCM under
  `SHA-256("halterio-app/{purpose}/{SESSION_SECRET}")`.
- **Single-flight refresh.** WorkOS refresh tokens are single-use. The server keeps the
  newest session per session id in memory and runs at most one refresh per session, so
  parallel requests and requests that still carry an older cookie never present a spent
  refresh token. **Run exactly one replica.** A restart loses that memory; sessions
  survive because the cookie is self-contained.
- **CSRF.** The custom header on `/api/*`, the Origin check on every non-GET, no CORS
  headers ever, `OPTIONS` is 405.
- **Headers.** A strict CSP on the app (`script-src 'self'`; `connect-src` this origin and
  the edge's http and ws origins; `frame-src` the providers' screen hosts in
  `screen-hosts.ts`, which the page checks too),
  plus nosniff, `x-frame-options: DENY`, referrer, permissions, COOP, HSTS on https and
  `x-robots-tag: noindex`.
- **Static files.** `/assets/*` is immutable for a year and a missing asset is a plain
  404, never the app shell. Paths without an extension get `index.html` (`no-cache`).
  gzip and brotli are computed once per file, at startup for the shell, scripts and styles.

## Deploy (Railway)

`apps/web/Dockerfile` builds the Vite app and runs this server; `apps/web/railway.json`
sets the healthcheck (`/healthz`) and restarts. Railway service `halterio-app` in the
`halterio` project (beside the landing site's `halterio-landing`), environment `production`,
region EU West, one replica, with the variables
`SITE_URL=https://app.halterio.com` and `SESSION_SECRET` (the Dockerfile sets
`NODE_ENV=production`; `EDGE_URL` and `WORKOS_CLIENT_ID` keep their production defaults).
Domains: `app.halterio.com` (CNAME at Porkbun) and `halterio-app-production-fe922897.up.railway.app`.
WorkOS has the redirect URI `https://app.halterio.com/auth/callback` on the production
client.

Every release deploys it from its tag (`scripts/publish-release.sh`, step 7). By hand:
`scripts/web/deploy.sh [ref]`, which deploys a `git archive` of `apps/web`, never a
working tree, and waits for `/healthz`.
