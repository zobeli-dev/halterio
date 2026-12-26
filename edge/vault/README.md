# halterio-vault

The credential vault Worker (design: `docs/design/cloud-device.md`, "Credential vault"). It
holds users' GitHub App connection and their own API keys (Anthropic, OpenAI) encrypted,
refreshes the GitHub token, and hands enrolled devices short-lived **grants**: access tokens
only, never refresh tokens.

It holds **no sign-in sessions**. Claude and ChatGPT logins are not stored, refreshed or
handed out here: a harness signs itself in on the machine where it runs
(`docs/design/agent-sign-in.md`). An earlier vault kept them under the `codex` and `claude`
providers; see [Deleting stored subscription logins](#deleting-stored-subscription-logins).

One subscription credential is kept, under `anthropic-key`: a **Claude plan token**
(`sk-ant-oat…`, kind `claude-plan`), which `claude setup-token` prints on the user's own
computer. It is static like a key (nothing to refresh), carries the plan the upload named,
stops being granted 360 days after the upload, and its grant says `kind: "claude-plan"` so
the machine gives it to Claude Code as `CLAUDE_CODE_OAUTH_TOKEN`
(`docs/design/agent-sign-in.md` §3.6, `src/providers/keys.ts`).

A second class, kept apart from all of the above, is the person's **own Cloud provider
account** (Boat, Fly.io Sprites, Freestyle, Railway, Daytona; `docs/design/cloud-providers.md`
§3): a pasted key, or OAuth tokens from the provider's own sign-in. See
[Cloud provider accounts](#cloud-provider-accounts).

## Trust boundary

- **No HTTP surface.** There are no routes, no workers.dev URL and no preview URLs, and `fetch`
  always answers 404. The only way in is the main edge Worker's service binding
  (`VAULT`, `entrypoint: "VaultApi"`), which passes an identity it has already verified
  (WorkOS user or runner JWT). The vault re-validates every field it receives.
- **Grants need a device signature.** The device key (Ed25519, enrolled per device) signs
  `halterio-vault-grant\n{userId}\n{deviceId}\n{provider}\n{ts}`. The `ts` must be within ±120 s and
  strictly greater than the device's last one. A GitHub grant names its repository in a second
  signature (`repoSig`, over `halterio-vault-grant-repo\n…\n{ts}\n{repo}`). Until the day in the
  var `UNSIGNED_REPOS_UNTIL`, a device from before it may leave it out until it has sent
  one. The device must be a Cloud device (`kind:
  "cloud"`), enrolled, not revoked, and listed in the credential's `authorizedDevices`. Only
  runner callers get grants, and only for their own device: a user token draws none.
- **Cloud sessions are children.** Each Cloud session sandbox enrolls its own key with
  `parentId` = the account's logical Cloud device. A credential connected once for that parent
  covers every session. Revoking the parent (even one that never enrolled a key) refuses all its
  children, present and future. Revoking a session touches only that session.
- **Vault-side GitHub calls.** `githubRepos` lists the repositories of the App installations
  the GitHub connection can reach, using the stored user token inside the vault, and returns
  metadata only. Pagination follows `next` links on `api.github.com` only.
- **GitHub grants are installation tokens.** The user token never leaves the vault. A `github`
  grant names `repo` (`owner/name`); the vault finds the installation on `owner` among the
  user's own installations (`/user/installations`, so nobody can name someone else's) and mints
  a one-hour installation token with an App JWT. Minted tokens are cached sealed per
  installation and reused while more than 15 minutes remain.
- **Nothing decrypts from storage alone.** Records are AES-256-GCM under a KEK held as a
  Worker secret (`VAULT_KEK`), never in Durable Object storage, and imported as a
  non-extractable key. AAD `{userId}|{provider}|{generation}` binds each ciphertext to its slot.
  The trade-off of not running an external KMS: secrets and DO storage are separate stores in
  the same Cloudflare account, so a storage dump alone decrypts nothing, but a compromise of
  the Cloudflare account itself could reach both.
- **One refresher per account.** Each `(user, provider)` is its own Durable Object, with a
  single-flight refresh gate. A new generation is persisted before any grant built from it is
  returned. Zero runtime dependencies (WebCrypto only).

## Cloud provider accounts

`src/compute.ts`, `src/compute-flow.ts` and `src/compute-vault.ts`. These credentials
(`ComputeProviderId`) are never granted to a device, never listed by `status` or `accounts`,
and leave the vault only through `leaseCompute`, an RPC for the edge acting for the person.
Runner callers are refused on every method.

- One object per person and provider (`compute1/{userId}/{provider}`), holding one credential
  per organization. A new one is a candidate until the edge has checked it with the provider
  and commits it under a connection id; a lease names that id, so a machine of an account that
  is no longer connected is never served another account's credential.
- Boat and Railway rotate refresh tokens and end the connection when an old one is used again.
  Only this object refreshes, one at a time, and stores the new tokens before it hands out the
  access token. A lease is good for at least 5 minutes.
- A browser sign-in is its own object (`flow1/{flowId}`): PKCE S256, 10 minutes, single use.
  The code is exchanged only by the POST of a page that named the Halterio account it is for.
- Disconnecting deletes the credential and revokes it where the provider has an endpoint for it.
- Another OAuth provider is one entry in `src/providers/compute-oauth.ts`.

## Secrets

```sh
cd edge/vault
openssl rand -base64 32 | npx wrangler secret put VAULT_KEK   # the KEK, see below
npx wrangler secret put GITHUB_APP_CLIENT_ID      # GitHub App (device flow + refresh; App JWT iss)
npx wrangler secret put GITHUB_APP_CLIENT_SECRET
npx wrangler secret put GITHUB_APP_PRIVATE_KEY < halterio.private-key.pem   # installation tokens
npx wrangler secret put GITHUB_APP_SLUG           # e.g. halterio, for the install link
npx wrangler secret put BOAT_OAUTH_CLIENT_ID      # optional: "Sign in with Boat", see below
npx wrangler secret put BOAT_OAUTH_CLIENT_SECRET
npx wrangler secret put RAILWAY_OAUTH_CLIENT_ID   # optional: "Login with Railway"
npx wrangler secret put RAILWAY_OAUTH_CLIENT_SECRET
npx wrangler secret put CANARY_USER_ID            # optional, see Canary
```

### The GitHub App

Settings → Developer settings → GitHub Apps → New:

- **Callback URL**: any (unused); **Enable Device Flow**: on; **Expire user authorization
  tokens**: on; webhooks: off.
- **Repository permissions**: Contents (read & write), Pull requests (read & write),
  Workflows (read & write, so agents can push changes under `.github/workflows`); Metadata
  (read) is implied. No account permissions.
- **Where can this App be installed**: any account.
- Generate a private key (GitHub downloads PKCS#1 PEM; the vault accepts it as is).

### The Cloud provider OAuth apps

Register one web app (with a secret) per provider, with the edge's callback as its redirect
URI: `https://api.halterio.com/cloud/oauth/boat/callback` and
`https://api.halterio.com/cloud/oauth/railway/callback` (staging: `api-staging.halterio.com`).
Without a provider's two secrets, that provider takes only a pasted key.

There are no vars. A missing or malformed `VAULT_KEK` (anything but base64 of 32 bytes) makes
every call that touches ciphertext answer `unavailable` (503). Nothing is cached as a failure,
so fixing the secret recovers immediately.

**Keep an offline copy of `VAULT_KEK`** (e.g. in the team password manager). Cloudflare secrets
are write-only, and without the key every stored credential is lost. To keep a copy, generate
the key into a file first (`openssl rand -base64 32 > kek.txt`), store it, pipe the file into
`wrangler secret put VAULT_KEK`, then delete the file.

### Rotating the KEK

Every envelope records the id of the key that sealed it: `v2.{kid}.{iv}.{ct}`, where `kid` is
the first 16 hex chars of SHA-256 of the key. Seals always use `VAULT_KEK`. Opens accept
`VAULT_KEK` or `VAULT_KEK_PREVIOUS`.

1. Set both secrets in one deploy, so no request sees the new key without the old one:

   ```sh
   # secrets.json: {"VAULT_KEK": "<new key>", "VAULT_KEK_PREVIOUS": "<current key>"}
   npx wrangler secret bulk secrets.json && rm secrets.json
   ```

   (Doing it one secret at a time, set `VAULT_KEK_PREVIOUS` first, then `VAULT_KEK`.)
2. Records migrate lazily. Whenever a record sealed under the previous key is opened (a grant,
   a refresh, the canary), it is re-sealed under the new key, keeping the same generation and
   AAD, and persisted before the call returns. Each migration logs a `vault.rewrap` line
   (`from`/`to` kids).
3. There is no bulk re-wrap: only the canary user is enumerable. A record nobody has used since
   the rotation stays sealed under the previous key and needs `VAULT_KEK_PREVIOUS` until it is
   accessed. Removing `VAULT_KEK_PREVIOUS` makes those records unreadable. Their grants then
   answer `unavailable` with "record sealed under key {kid}, which is no longer configured", and
   in practice those users must reconnect (a fresh upload or device flow overwrites the record).
   So keep the previous key configured until the next rotation, not just for a few days.

## Canary

A daily cron (`0 6 * * *`) force-refreshes `CANARY_USER_ID`'s GitHub credential through the
same gate real grants use, and checks the GitHub App's credentials (`GET /app` with an App
JWT; status `app_valid` / `app_rejected`). For a credential that cannot be refreshed, it
checks that more than 30 days remain. Each result is stored in that account DO's
`canary` table and logged as `{"event":"vault.canary","provider","ok","status"}`.

To set it up, create a dedicated user, connect its credentials through the normal app flows,
then set `CANARY_USER_ID` to that user's id. Alert on `vault.canary` lines with `ok=false` in
Workers observability. Statuses: `refreshed` / `valid` (ok); `missing`, `needs_reconnect`,
`upstream`, `expiring`, `not_refreshable`, `error`.

## Deleting stored subscription logins

The `codex` (ChatGPT `auth.json`) and `claude` (Claude login or setup token) providers are
retired (`RETIRED_PROVIDERS` in `src/api.ts`). Every call naming one is refused
(`bad_request`), and `purgeRetired(caller)` deletes the caller's two objects
(`acct1/{userId}/codex`, `acct1/{userId}/claude`) with `deleteAll()`: envelopes, bookkeeping,
canary rows and meta, tables included. It never opens a GitHub or API-key object, refuses an
object owned by another user, is idempotent, and logs `vault.purge_retired` plus a
`purge_retired` audit entry per provider that held anything. It runs:

- on each user's first `status` after the upgrade (a `retired_purged` flag in their devices
  object makes it once);
- for every Cloud user, once, from the edge's hourly cron (`purgeRetiredVaultLogins` in
  `edge/src/cloud/billing.ts`, over CloudIndex), which logs `cloud.purge_retired` with the
  totals and marks the sweep done in CloudIndex only when every user succeeded.

Deploy the vault before (or with) the edge: an edge whose cron calls `purgeRetired` on an older
vault fails the sweep and retries it the next hour.

## Kill switches

| Scope | How | Effect |
| --- | --- | --- |
| Device | `revokeDevice` (Settings → Cloud, or deleting the Cloud device) | That key and that device id can never draw grants again; re-enrolling needs a new id and a new key |
| User | `setDisabled(true)` | Grants, reads and uploads refused (403), and Cloud provider leases other than to stop or delete a machine; revoke/disconnect/re-enable still work |
| Global | `npx wrangler secret put VAULT_DISABLED` with value `1` | Every call refused (503), except Cloud provider leases to stop or delete a machine, and disconnecting |
| Global, crypto | Delete `VAULT_KEK` (keep the offline copy) | Nothing can be decrypted (503) until it is restored |

Consumers cache grants until `expiresAt`, so a kill switch stops new grants immediately, and
already-issued tokens age out on their own. API keys get 1 h grants for this reason, and GitHub
grants are one-hour installation tokens.

## Development

```sh
npm install
npm run typecheck
npm test            # unit (Node) + workerd (vitest-pool-workers, fixed test KEKs, stubbed upstreams)
npm run deploy      # its own deploy job; never part of the edge deploy
```
