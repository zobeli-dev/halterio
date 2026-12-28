# Self-hosting the edge

Halterio works fully **local-only** with no account. The edge (`edge/`, a Cloudflare
Worker with Durable Objects) is only needed for:

- multi-device sync (workspace registry + chat rooms),
- the account relay for remote control between devices that can't reach each other
  directly (the Direct Link in [design/remote-control.md](../design/remote-control.md)
  needs no edge on a LAN or tailnet),
- the release feed for the updater, attachments (R2), and optional Cloud computers and
  sandboxes, which run in each person's own cloud provider account.

Halterio's hosted edge:

| | Edge | WorkOS environment |
| --- | --- | --- |
| Production (the app's default) | `https://api.halterio.com` | Production, `client_01M5VYEARPK8GTADHY01FMACQX` |
| Staging (`scripts/staging-app.sh`) | `https://api-staging.halterio.com` | Staging, `client_01M5VYE9FWA2S6P0382VX2AC3K` |

Each is also served on its original workers.dev name, which releases up to 0.6.x have
built in. Keep `workers_dev` on in
`edge/wrangler.jsonc`, and keep both callback URLs registered in WorkOS
(`/auth/cli/callback` on each name), or those installs lose sign-in, sync and updates.

Nothing leaves the machine until the user signs in. The rest of this guide is
for running your own edge.

## 1. Requirements

- A Cloudflare account (Workers Paid is needed for Durable Objects with SQLite
  storage, R2 and Workflows).
- A [WorkOS](https://workos.com) project with AuthKit for sign-in, or `AUTH_MODE=dev`
  for a private test edge.
- Node.js 22.19+, `npx wrangler login`.

## 2. Configure

1. `edge/wrangler.jsonc`:
   - set `account_id` (or export `CLOUDFLARE_ACCOUNT_ID`),
   - add `routes` for your zone (examples are in the file), or keep
     `workers_dev: true` and use the `*.workers.dev` URL,
   - set `vars.WORKOS_CLIENT_ID` to your AuthKit client id,
   - leave the Cloud settings unset unless you want Cloud (section 6).
2. Secrets:
   ```bash
   cd edge
   npx wrangler secret put WORKOS_API_KEY
   cd vault
   npx wrangler secret put VAULT_KEK          # base64 of 32 random bytes
   ```
   The full list (APNs, GitHub App, runner JWT keys) is documented in comments in
   `edge/wrangler.jsonc` and `edge/vault/wrangler.jsonc`.
3. R2 buckets: create `halterio-blobs` and `halterio-releases`.

## 3. Deploy

The vault deploys first, because the edge has a service binding to it:

```bash
cd edge/vault && npm ci && npx wrangler deploy
cd ..        && npm ci && npm test && npx wrangler deploy
curl https://<your-edge>/health          # {"ok":true,…}
```

CI can do this on pushes to `main` (`.github/workflows/deploy.yml`) once the repo
has the `CLOUDFLARE_API_TOKEN` secret and the `CLOUDFLARE_ACCOUNT_ID` variable. The
vault job waits on the `vault-production` environment's reviewers.

## 4. Point the app at it

For one machine:

```bash
HALTERIO_EDGE_URL=https://<your-edge> HALTERIO_WORKOS_CLIENT_ID=client_... halterio
```

For builds you distribute, set `DEFAULT_EDGE_URL` and `DEFAULT_WORKOS_CLIENT_ID` in
`apps/halterio/src/lib.rs`. The phone apps have their own copy in `AccountStore.swift`
(iOS) and `AccountStore.kt` (Android).

Then sign in:

```bash
halterio daemon stop
halterio login
halterio daemon start
```

## 5. Dev edge without WorkOS

```bash
cd edge && npm ci && npm run dev       # wrangler dev on :27640 with AUTH_MODE=dev
HALTERIO_EDGE_URL=http://127.0.0.1:27640 HALTERIO_EDGE_TOKEN=alice@dev-org halterio headless
```

In dev mode the bearer *is* the identity (`userId@orgId`), so never expose a dev
edge publicly.

`scripts/e2e-smoke.sh` runs two headless engines against a local edge with the mock
harness: it installs the edge's dependencies when they are missing, starts `wrangler dev`
in dev auth on :27640 (or reuses one already running there), builds `halterio` and the
`e2e_driver` example, and checks that a chat created on one engine and run from the other
syncs both ways. It uses fixed `/tmp` folders and IPC ports 27801 and 27802, so run one at
a time per machine. Last run end to end on Linux on 2026-11-20 (E4).

## 6. Cloud (optional)

Cloud computers and sandboxes are made in the account of the person who uses them, at a cloud
provider they connect in Settings → Cloud ([cloud-providers.md](../design/cloud-providers.md)). Your
edge needs no provider account and no payment setup: the provider bills the person.

1. **Runner keys.** Set `RUNNER_JWT_PRIVATE_KEY` and `RUNNER_JWT_PUBLIC_KEY` on the edge, an ES256
   key pair as JWK JSON (the comments in `edge/wrangler.jsonc` say how they are used). Without them
   Cloud reads as unavailable.
2. **Providers.** `CLOUD_PROVIDERS` in `edge/wrangler.jsonc` names the ones people may connect, ids
   separated by commas or spaces:

   | Id | Provider | Runs | Connect |
   | --- | --- | --- | --- |
   | `boat` | Boat | Cloud computers, sandboxes | sign in, or an API key |
   | `sprites` | Fly.io Sprites | Cloud computers, sandboxes | an API key |
   | `freestyle` | Freestyle | Cloud computers, sandboxes | an API key |
   | `railway` | Railway | sandboxes | sign in, or an API key |
   | `daytona` | Daytona | sandboxes | an API key |

   Halterio's own edge lists a provider only after a live check with a real account
   (cloud-providers.md §8). Under `AUTH_MODE=dev` all of them are offered.
3. **Sign in at a provider** is optional; without it people paste an API key. It needs an OAuth app
   of yours at that provider, with this redirect address:

   ```
   https://<your-edge>/cloud/oauth/boat/callback
   https://<your-edge>/cloud/oauth/railway/callback
   ```

   For Boat, run `boat app create "<name>" --redirect-uri <address>`, or use the Apps tab of
   Boat's dashboard. The app's name can't contain "boat". Then give the **vault** its client id
   and secret:

   ```bash
   cd edge/vault
   npx wrangler secret put BOAT_OAUTH_CLIENT_ID
   npx wrangler secret put BOAT_OAUTH_CLIENT_SECRET
   npx wrangler secret put RAILWAY_OAUTH_CLIENT_ID
   npx wrangler secret put RAILWAY_OAUTH_CLIENT_SECRET
   ```

   If you also run the web app, list its address in the edge's `CLOUD_RETURN_ORIGINS`, so a
   sign-in started there returns to it.
4. **Base image at Boat** (optional). The edge's `BOAT_BASE_SHARE` secret is the share code (`bsh_…`) of a saved
   snapshot with Halterio and the agents already installed
   ([releasing.md](releasing.md#cloud-base-image)). Unset, a machine at Boat starts plain and
   installs Halterio, which takes about a minute more, as at every other provider.
5. **The machines must reach your edge**: they download Halterio from its `/releases` and sign in
   to it. Set `CLOUD_EDGE_URL` if that address isn't the one people use.

The provider credentials are in the vault, encrypted with `VAULT_KEK`, and no route returns them.
To stop all use of them, set `VAULT_DISABLED=1` on the vault: nothing new starts, and machines can
still be stopped and deleted.

There is no Stripe setup and no operator credit route any more. An edge that sold plans before
2026-12-22 should cancel its subscriptions, turn the Stripe webhook off and delete the `STRIPE_*`
secrets. Keep `BOAT_API_KEY` only while machines made on your own Boat account are left.

## Trust note

Devices signed in to the same account are **fully trusted peers**: they can read and
write each other's workspace files. Only sign in devices you trust. For scoped,
per-device access use the Direct Link instead.
