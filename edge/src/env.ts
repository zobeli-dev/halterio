import type { VaultRpc } from "../vault/src/api";
import type { CloudAccount, LifecycleParams, ProvisionParams } from "./cloud/cloud-account";
import type { CloudIndex } from "./cloud/cloud-index";
import type { BotIndex } from "./bot/bot-index";
import type { ComputerParams } from "./cloud/computers";
import type { SandboxParams } from "./cloud/sandboxes";
import type { DeletionParams } from "./deletion-workflow";

export interface Env {
  SESSION_ROOMS: DurableObjectNamespace;
  DEVICE_ROOMS: DurableObjectNamespace;
  PREVIEW_ROOMS: DurableObjectNamespace;
  /** Per-user workspace registries (`reg1/{orgId}/{userId}`) — the row-table
   * replacement for the Loro workspace doc (docs/registry-sync.md). */
  REGISTRY_ROOMS: DurableObjectNamespace;
  /** chat2 session rooms (`chat2/{chatId}`) — dumb authenticated log relays
   * replacing SessionRoom's loro-aware s2 rooms (docs/chat2-sync.md). */
  CHAT_ROOMS: DurableObjectNamespace;
  BLOBS: R2Bucket;
  /** Release artifacts (headless tarballs, dmgs, latest.txt) served at
   * /releases/* for the curl-install flow. */
  RELEASES: R2Bucket;
  WORKOS_CLIENT_ID: string;
  /** "workos" (verify AuthKit JWTs) or "dev" (bearer == userId, never prod). */
  AUTH_MODE: string;
  /** Extra release signing keys the Cloud install scripts trust, base64,
   * comma-separated: honoured only under AUTH_MODE=dev, for
   * scripts/cloud-dev.sh's throwaway-signed builds (release-keys.ts). */
  RELEASE_DEV_PUBLIC_KEYS?: string;
  /** Optional overrides for the WorkOS trust anchor. */
  WORKOS_ISSUER?: string;
  WORKOS_JWKS_URL?: string;
  /** WorkOS secret API key (wrangler secret) — powers the absorbed /auth/*
   * routes (code exchange, refresh, orgs). Unset ⇒ those routes answer 501,
   * matching the old apps/server dev-mode behavior. */
  WORKOS_API_KEY?: string;
  /** APNs auth key (contents of AuthKey_XXXX.p8, wrangler secret) and its
   * key id. Unset ⇒ session notifications are decided and logged, not sent. */
  APNS_KEY_P8?: string;
  APNS_KEY_ID?: string;
  /** Apple team id and the app's bundle id (defaults: the Halterio iOS app). */
  APNS_TEAM_ID?: string;
  APNS_TOPIC?: string;

  // ── Cloud device (docs/design/cloud-device.md). Every binding is optional:
  //    deployments without them (the dev/test wrangler configs) answer
  //    `available: false` / 503 on the Cloud routes and nothing else changes.
  /** Per-user Cloud account: connections, projects, machines (`cloud1/{orgId}/{userId}`). */
  CLOUD_ACCOUNTS?: DurableObjectNamespace<CloudAccount>;
  /** Every user who ever had Cloud (`index1`), for the hourly walk. */
  CLOUD_INDEX?: DurableObjectNamespace<CloudIndex>;
  CLOUD_PROVISION?: Workflow<ProvisionParams>;
  CLOUD_WAKE?: Workflow<LifecycleParams>;
  CLOUD_SLEEP?: Workflow<LifecycleParams>;
  CLOUD_DELETE?: Workflow<LifecycleParams>;
  /** Cloud computer lifecycles (cloud/computers.ts). */
  CLOUD_COMPUTER?: Workflow<ComputerParams>;
  /** Cloud sandbox lifecycles (cloud/sandboxes.ts, sandbox-workflow.ts). */
  CLOUD_SANDBOX?: Workflow<SandboxParams>;
  /** halterio-vault's `VaultApi` entrypoint (service binding; no HTTP). */
  VAULT?: VaultRpc;
  /** The cloud providers people may connect here (their ids, by commas or
   * spaces): the ones that passed the live check
   * (docs/design/cloud-providers.md §8). One left out still serves the
   * machines it has. Unset ⇒ none (every one under AUTH_MODE=dev). */
  CLOUD_PROVIDERS?: string;
  /** Web origins the end of a provider's browser sign-in may return to
   * (`returnTo`), by commas or spaces. Unset ⇒ it ends on this edge's own
   * page. */
  CLOUD_RETURN_ORIGINS?: string;
  /** Machine auto-stop, seconds; unset = none where the provider account
   * allows that (idle sleep is ours), else the longest it takes. */
  CLOUD_TTL_SECONDS?: string;
  /** The API key of Halterio's own Boat account (secret): only for the
   * machines made on it before people connected their own accounts. Nothing
   * new is made there. Unset ⇒ those machines are out of reach. */
  BOAT_API_KEY?: string;
  /** Default `https://boat.dev/api/v1`. */
  BOAT_API_BASE?: string;
  /** Share code of Halterio's prepared Boat image (secret): new Cloud
   * computers and sandboxes at Boat start from it. Unset, or refused ⇒ Boat's
   * plain machine and a full install. */
  BOAT_BASE_SHARE?: string;
  /** Origin session engines talk to; default = the creating request's
   * origin. For dev tunnels. */
  CLOUD_EDGE_URL?: string;
  /** Origin whose `/releases/*` new Cloud computers download the engine from
   * (default: CLOUD_EDGE_URL, else this edge). */
  CLOUD_RELEASES_URL?: string;
  /** Where session machines check their repository out (default
   * `/home/user`); a local stack whose machines are processes on one
   * computer points it at a scratch folder (scripts/cloud-dev.sh). */
  CLOUD_PROJECTS_ROOT?: string;
  /** An ISO date (UTC). Until then a Cloud computer may still ask for GitHub
   * repositories no app allowed it, for apps up to 0.13.0, which allow none
   * (C-02). Unset ⇒ only allowed ones. */
  OPEN_COMPUTER_REPOS_UNTIL?: string;
  /** Machine size for session sandboxes: small · default · large. */
  CLOUD_MACHINE?: string;
  /** ES256 JWK (JSON) pair for runner JWTs (secrets). */
  RUNNER_JWT_PRIVATE_KEY?: string;
  RUNNER_JWT_PUBLIC_KEY?: string;
  /** `on` lets people delete their account (account-deletion.ts). Unset or
   * anything else ⇒ 404. Off until every step of
   * docs/design/account-deletion.md §6 is and has run on staging. */
  ACCOUNT_DELETION?: string;
  ACCOUNT_DELETE?: Workflow<DeletionParams>;
  /** Opens `POST /maintenance/rooms` to its bearer (owned-rooms.ts; secret, 32
   * characters or more), for scripts/owned-rooms.mjs. Unset ⇒ 404. Set it for
   * a sweep, then delete it. */
  MAINTENANCE_KEY?: string;
  /** Outside calls to automations' webhooks (cloud/hooks.ts, H15/HB1):
   * `on` turns on `POST /hooks/{hookId}` and the registration routes.
   * Unset or anything else ⇒ every one of them answers 404. Off on every
   * deployment until the owner decides retention, wake cost and signed-out
   * behaviour (docs/design/halterio-bot.md, HB1). */
  HOOKS_INTAKE?: string;

  /** Rate limits (rate-limits.ts): sign-in and enrollment per address, new
   * workspaces per address. Unset ⇒ none (local dev, tests). */
  RATE_SIGN_IN?: RateLimit;
  RATE_WORKSPACES?: RateLimit;

  // ── The Halterio bot, v1: Linear and GitHub (src/bot/, docs/design/
  //    halterio-bot.md §11). Off unless BOT_INTAKE is `on`.
  /** `on` turns on every `/bot/*` route; unset or anything else ⇒ each one
   * answers 404, and tasks still waiting are dropped. */
  BOT_INTAKE?: string;
  /** Identity links, sealed Linear app tokens, task → account (`bot1`). */
  BOT_INDEX?: DurableObjectNamespace<BotIndex>;
  /** The Linear OAuth app "Halterio" (public, actor `app`): client id and
   * secret (secrets), and its webhook's signing secret. */
  LINEAR_BOT_CLIENT_ID?: string;
  LINEAR_BOT_CLIENT_SECRET?: string;
  LINEAR_BOT_WEBHOOK_SECRET?: string;
  /** The Halterio GitHub App's webhook secret (`/bot/github/webhook`). The
   * App's own key stays in the vault. */
  GITHUB_APP_WEBHOOK_SECRET?: string;
  /** The GitHub App's slug: `@<slug>` summons the bot too (besides
   * `@halterio`), and its own comments are ignored. */
  GITHUB_APP_SLUG?: string;
  /** Where people link Linear and GitHub (default
   * https://app.halterio.com/settings/integrations). */
  BOT_CONNECT_URL?: string;
  /** API origins (tests point them at fakes): default
   * https://api.linear.app and https://api.github.com. */
  BOT_LINEAR_API_URL?: string;
  BOT_GITHUB_API_URL?: string;
}

/** APNs settings, when push is set up for this deployment. */
export const apnsConfig = (env: Env) =>
  env.APNS_KEY_P8 && env.APNS_KEY_ID
    ? {
        keyP8: env.APNS_KEY_P8,
        keyId: env.APNS_KEY_ID,
        teamId: env.APNS_TEAM_ID ?? "5XY3M483YQ",
        topic: env.APNS_TOPIC ?? "dev.halterio.ios"
      }
    : undefined;

/** Header the Worker stamps on requests it forwards into DOs after verifying
 * the caller's JWT. DOs trust it blindly — they are only reachable through
 * the Worker (design §2: "DO never sees an unauthenticated frame"). */
export const AUTH_USER_HEADER = "x-halterio-auth-user";

/** Header the Worker stamps with the verified token's sign-in (`sid`), so a
 * room can close a socket once that sign-in has ended (ended-sessions.ts).
 * Same strip-then-stamp discipline; `RUNNER_SIGN_IN` for a token that names
 * none, and for a runner, unless its device is named too. */
export const SESSION_HEADER = "x-halterio-session";

/** Header the Worker stamps on requests forwarded into workspace-doc rooms
 * (`ws/{orgId}`). Membership (JWT org claim == orgId) is enforced at the
 * Worker; the SessionRoom DO sees this and skips its per-chat
 * claim-on-first-join ownership discipline for the room. */
export const ROOM_KIND_HEADER = "x-halterio-room-kind";

/** Header the Worker stamps on every DO forward made with a RUNNER bearer
 * (the Cloud device): the verified device id from the runner JWT's `dev`
 * claim. Always stripped from inbound requests first, so only the Worker can
 * assert it. RegistryRoom restricts such callers to rows their device owns
 * (registry-runner.ts). */
export const RUNNER_DEVICE_HEADER = "x-halterio-runner-device";

/** Companion of RUNNER_DEVICE_HEADER: the runner's account (logical Cloud
 * device, JWT `cld`). A session runner may read its account's project
 * spaces. Same strip-then-stamp discipline. */
export const RUNNER_ACCOUNT_HEADER = "x-halterio-runner-account";

/** Header the Worker stamps on a machine's preview connection: it only
 * publishes there. */
export const PREVIEW_PUBLISHER_HEADER = "x-halterio-preview-publisher";

/** A request's headers without any that only the Worker may set. Every route
 * into a room starts from these, then stamps what it verified. */
export const callerHeaders = (request: Request): Headers => {
  const headers = new Headers(request.headers);
  for (const name of [AUTH_USER_HEADER, SESSION_HEADER, ROOM_KIND_HEADER, RUNNER_DEVICE_HEADER, RUNNER_ACCOUNT_HEADER, PREVIEW_PUBLISHER_HEADER]) headers.delete(name);
  return headers;
};
