/**
 * The vault's RPC surface (docs/design/cloud-device.md). The vault Worker has
 * no routes: the main edge Worker reaches it only through the `VAULT` service
 * binding (`entrypoint: "VaultApi"`) and passes the identity it already
 * verified. This file is types only, so the main Worker can `import type`
 * it without pulling vault code into its bundle.
 */

/**
 * What the vault holds: the GitHub App connection, the user's own API keys
 * and, under `anthropic-key`, a Claude plan token (`claude setup-token`,
 * docs/design/agent-sign-in.md §3.6). Sign-in sessions (a Claude or ChatGPT
 * login with its refresh token) are not among them: a harness signs itself
 * in on the machine where it runs.
 */
export type VaultProviderId = "github" | "anthropic-key" | "openai-key";

export const VAULT_PROVIDERS: readonly VaultProviderId[] = ["github", "anthropic-key", "openai-key"];

/**
 * Providers the vault used to hold — subscription logins (`codex`: a ChatGPT
 * `auth.json`; `claude`: a Claude login or setup token). Nothing reads or
 * stores them any more; `purgeRetired` deletes what an earlier vault stored.
 */
export type RetiredProviderId = "codex" | "claude";

export const RETIRED_PROVIDERS: readonly RetiredProviderId[] = ["codex", "claude"];

/**
 * Cloud providers a person's own account can be connected on
 * (docs/design/cloud-providers.md §3). A class of its own, never a
 * {@link VaultProviderId}: a compute credential is not granted to devices,
 * not listed by `status` or `accounts`, and has no `authorizedDevices`. It
 * leaves the vault only through `leaseCompute`.
 *
 * `fake` is the edge's local provider (AUTH_MODE=dev); the edge never offers
 * it anywhere else, and its "credentials" open nothing.
 */
export type ComputeProviderId = "boat" | "sprites" | "freestyle" | "railway" | "daytona" | "fake";

export const COMPUTE_PROVIDERS: readonly ComputeProviderId[] = [
  "boat",
  "sprites",
  "freestyle",
  "railway",
  "daytona",
  "fake"
];

/** Identity the main Worker verified (WorkOS JWT or runner JWT). */
export interface VaultCaller {
  readonly userId: string;
  readonly orgId: string;
  /** `runner` callers may only request grants for their own device. */
  readonly kind: "user" | "runner";
  /** Present for runners (from the runner JWT's `dev` claim). */
  readonly deviceId?: string;
}

export type VaultErrorCode =
  | "disabled"
  | "bad_request"
  | "forbidden"
  | "not_found"
  | "bad_signature"
  | "stale"
  | "device_unknown"
  | "device_revoked"
  | "not_authorized"
  | "needs_reconnect"
  | "upstream"
  | "unavailable";

export type VaultResult<T> =
  | { readonly ok: true; readonly value: T }
  | {
      readonly ok: false;
      readonly error: VaultErrorCode;
      readonly message: string;
      /** HTTP status the main Worker should answer with. */
      readonly status: number;
    };

/** One provider's connection, summarized from its active account (else its
 * most recent one). */
export interface VaultConnectionView {
  readonly provider: VaultProviderId;
  readonly status: "connected" | "needsReconnect";
  readonly authorizedDevices: readonly string[];
  /** Email / GitHub login / `…abcd` key suffix. Never secret material. */
  readonly account?: string;
  readonly updatedAt: number;
  /** How many accounts the provider holds (one is used: the active one). */
  readonly accounts?: number;
  /** Whether one of them is active (grants come from it). */
  readonly hasActive?: boolean;
}

/**
 * One stored login of a provider. A provider holds any number; grants come
 * from the ACTIVE one. Storing one already stored replaces it (same API key,
 * same GitHub login), anything else adds one; the new one becomes active.
 */
export interface VaultAccountView {
  /** Stable id within the provider. */
  readonly slot: string;
  readonly status: "connected" | "needsReconnect";
  readonly active: boolean;
  /** `claude-plan`: a Claude plan token stored under `anthropic-key`. */
  readonly kind: "api-key" | "github" | "claude-plan";
  /** GitHub login / `…abcd` key suffix. Never secret. */
  readonly account?: string;
  readonly authorizedDevices: readonly string[];
  readonly createdAt: number;
  readonly updatedAt: number;
}

export interface VaultDeviceView {
  readonly deviceId: string;
  readonly kind: "laptop" | "cloud";
  readonly enrolledAt: number;
  readonly revokedAt?: number;
  readonly parentId?: string;
}

/** One repository from `githubRepos` (mirrors Rust `GithubRepo`). */
export interface GithubRepoView {
  readonly fullName: string;
  readonly cloneUrl: string;
  readonly defaultBranch: string;
  readonly private: boolean;
  readonly description?: string;
  /** Unix ms of the last push. */
  readonly pushedAt: number;
}

export interface VaultStatusView {
  readonly connections: readonly VaultConnectionView[];
  readonly devices: readonly VaultDeviceView[];
  readonly available: true;
  /** Where the user installs the GitHub App on accounts / repositories
   * (absent when the App isn't configured). */
  readonly githubInstallUrl?: string;
}

/**
 * Upload material per provider:
 * - `anthropic-key` / `openai-key`: `{ key }` — the user's own API key.
 * - `anthropic-key` also takes a Claude plan token (`sk-ant-oat…`, from
 *   `claude setup-token` on the user's computer) as `{ key, plan? }`, where
 *   `plan` is that computer's Claude plan (`max`, `pro`, …).
 * - `github`: not uploadable; use the device flow. The resulting user token
 *   stays in the vault: `github` grants are App installation tokens.
 *
 * Sign-in sessions are refused: the vault never stores or refreshes a
 * Claude or ChatGPT login (docs/design/agent-sign-in.md, rule 2).
 */
export type VaultMaterial = { readonly key: string; readonly plan?: string };

export interface PutCredentialRequest {
  readonly material: VaultMaterial;
  readonly authorizedDevices: readonly string[];
}

/** `purgeRetired` reply: how many stored logins of retired providers it
 * deleted (0 once there is nothing left). */
export interface PurgeRetiredView {
  readonly removed: number;
}

export interface EnrollDeviceRequest {
  readonly deviceId: string;
  readonly kind: "laptop" | "cloud";
  /** Raw 32-byte Ed25519 public key, base64url (no padding). */
  readonly publicKey: string;
  /**
   * Cloud session devices: the account's logical Cloud device id. A grant is
   * authorized when the credential's `authorizedDevices` lists the device
   * itself OR its parent, so connecting a provider "for Cloud" once covers
   * every session sandbox. Revoking the parent revokes all its children.
   */
  readonly parentId?: string;
}

/**
 * `sig` = base64url Ed25519 signature by the device key over the UTF-8 bytes of
 * `halterio-vault-grant\n{userId}\n{deviceId}\n{provider}\n{ts}`. `ts` is Unix ms,
 * accepted within ±120 s and strictly greater than the device's last accepted
 * grant `ts` (replay fence).
 */
export interface GrantRequest {
  readonly provider: VaultProviderId;
  readonly deviceId: string;
  readonly ts: number;
  readonly sig: string;
  /**
   * `github` only, and required there: the `owner/name` the device works on.
   * Selects which of the user's App installations to mint for (the one on
   * `owner`); the token reaches that one repository.
   */
  readonly repo?: string;
  /**
   * The device's signature over the repository too:
   * `halterio-vault-grant-repo\n{userId}\n{deviceId}\n{provider}\n{ts}\n{repo}`
   * (C-08). A grant with a repository and no valid `repoSig` is refused,
   * unless UNSIGNED_REPOS_UNTIL is still ahead and the device never sent one.
   */
  readonly repoSig?: string;
}

export interface Grant {
  readonly provider: VaultProviderId;
  /** Provider access token (or the API key for `*-key` providers). For
   * `github`: an App installation token (one hour, acts as the App). */
  readonly accessToken: string;
  /** Unix ms. The consumer may cache the grant until then (offline fallback). */
  readonly expiresAt: number;
  /** GitHub login / `…abcd` key suffix, for display. */
  readonly account?: string;
  readonly generation: number;
  /** `anthropic-key` only: `accessToken` is a Claude plan token, which
   * Claude Code takes as `CLAUDE_CODE_OAUTH_TOKEN`. */
  readonly kind?: "claude-plan";
  /** A plan token's plan (`max`, `pro`, …), when known. */
  readonly plan?: string;
}

export interface GithubDeviceStart {
  readonly flowId: string;
  readonly userCode: string;
  readonly verificationUri: string;
  readonly intervalSecs: number;
  readonly expiresAt: number;
}

export interface GithubDevicePoll {
  readonly state: "pending" | "connected" | "failed";
  readonly account?: string;
  readonly error?: string;
}

/** A credential just stored, not in use yet: the edge checks it with the
 * provider, then `commitCompute`s it (or drops it with `disconnectCompute`).
 * One left behind is deleted after 15 minutes. */
export interface ComputeCandidate {
  readonly credentialId: string;
}

export interface ComputeFlowStart {
  readonly flowId: string;
  /** The provider's consent page. */
  readonly url: string;
  readonly intervalSecs: number;
  readonly expiresAt: number;
}

export interface ComputeFlowPoll {
  readonly state: "pending" | "connected" | "failed";
  /** A sentence for the person. */
  readonly error?: string;
}

/** What the edge's callback page shows before anything is connected. */
export interface ComputeConsent {
  readonly provider: ComputeProviderId;
  /** The Halterio account that asked, as the edge named it at the start. */
  readonly who: string;
  /** One-time: the page's POST must bring it back with the same code. */
  readonly confirm: string;
}

/** A finished code exchange: whose it is (from the flow, never from the
 * browser), and what the provider withheld. */
export interface ComputeFlowResult extends ComputeCandidate {
  readonly userId: string;
  readonly orgId: string;
  readonly provider: ComputeProviderId;
  /** Scopes asked for and not granted. */
  readonly missing: readonly string[];
  readonly returnTo?: string;
}

export interface ComputeLeaseRequest {
  /** The connection (or a candidate's `credentialId`). Another account
   * connected since has another id, so an old one is never served its
   * credential. */
  readonly connectionId: string;
  /** `cleanup` (stop, delete) stays available behind both kill switches. */
  readonly purpose: "use" | "cleanup";
  /** The provider answered 401 to the lease of `generation`: a new token,
   * unless one was already made since. */
  readonly fresh?: boolean;
  readonly generation?: number;
}

export interface ComputeLease {
  /** The bearer for the provider's API. Never stored, logged or returned by
   * a workflow step. */
  readonly token: string;
  readonly kind: "browser" | "key";
  readonly generation: number;
  /** Unix ms, for a token that expires. */
  readonly expiresAt?: number;
}

/**
 * The compute class's methods (docs/design/cloud-providers.md §3). A runner
 * is refused on every one that takes a caller. The flow methods without a
 * caller serve the provider's callback, which has no Halterio session: the
 * `state` (32 random bytes, sent only to the person's browser) stands in for
 * it, and whose account a flow is for comes from the flow.
 */
export interface ComputeRpc {
  /** The providers with browser sign-in set up (an OAuth client here). */
  computeSignIns(): Promise<VaultResult<readonly ComputeProviderId[]>>;
  putComputeKey(caller: VaultCaller, provider: ComputeProviderId, key: string): Promise<VaultResult<ComputeCandidate>>;
  startComputeFlow(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly redirectUri: string; readonly who: string; readonly returnTo?: string }
  ): Promise<VaultResult<ComputeFlowStart>>;
  /** The person's own flow; `not_found` for anyone else's. */
  computeFlow(caller: VaultCaller, flowId: string): Promise<VaultResult<ComputeFlowPoll>>;
  describeComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
  }): Promise<VaultResult<ComputeConsent>>;
  /** Exchange the code, once. The credential is stored as a candidate. */
  finishComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly code: string;
    readonly confirm: string;
  }): Promise<VaultResult<ComputeFlowResult>>;
  /** How it ended, for the app's poll: connected, or `error`. */
  settleComputeFlow(request: {
    readonly provider: ComputeProviderId;
    readonly state: string;
    readonly error?: string;
  }): Promise<VaultResult<null>>;
  /** Put a candidate in use as `connectionId`, in place of the
   * organization's previous credential for the provider. `signIn` is whose
   * sign-in at the provider it is: ending one of a person's connections there
   * can end their others, so a credential is only revoked when every other
   * one kept is known to be somebody else's. */
  commitCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: { readonly credentialId: string; readonly connectionId: string; readonly signIn?: string }
  ): Promise<VaultResult<null>>;
  leaseCompute(
    caller: VaultCaller,
    provider: ComputeProviderId,
    request: ComputeLeaseRequest
  ): Promise<VaultResult<ComputeLease>>;
  /** Delete a connection's credential (or a candidate) and revoke it at the
   * provider when that can be done. Idempotent. */
  disconnectCompute(caller: VaultCaller, provider: ComputeProviderId, id: string): Promise<VaultResult<null>>;
}

/** The GitHub user behind a person's GitHub connection. */
export interface GithubIdentityView {
  readonly id: number;
  readonly login: string;
}

/** `openSystem`'s answer. `resealed`: the envelope was sealed under the
 * previous KEK; store this one in its place. */
export interface OpenedSystemSecret {
  readonly plaintext: string;
  readonly resealed?: string;
}

/** A Halterio bot reply token: one repository, issues and pull requests only. */
export interface BotGithubToken {
  readonly token: string;
  readonly expiresAt: number;
}

/** The `VaultApi` WorkerEntrypoint's methods, as seen through the binding. */
export interface VaultRpc extends ComputeRpc {
  status(caller: VaultCaller): Promise<VaultResult<VaultStatusView>>;
  putCredential(
    caller: VaultCaller,
    provider: VaultProviderId,
    request: PutCredentialRequest
  ): Promise<VaultResult<VaultStatusView>>;
  authorize(
    caller: VaultCaller,
    provider: VaultProviderId,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<VaultStatusView>>;
  disconnect(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<VaultStatusView>>;
  enrollDevice(caller: VaultCaller, request: EnrollDeviceRequest): Promise<VaultResult<VaultStatusView>>;
  revokeDevice(caller: VaultCaller, deviceId: string): Promise<VaultResult<VaultStatusView>>;
  /** Per-user kill switch. */
  setDisabled(caller: VaultCaller, disabled: boolean): Promise<VaultResult<VaultStatusView>>;
  grant(caller: VaultCaller, request: GrantRequest): Promise<VaultResult<Grant>>;
  githubDeviceStart(
    caller: VaultCaller,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<GithubDeviceStart>>;
  githubDevicePoll(caller: VaultCaller, flowId: string): Promise<VaultResult<GithubDevicePoll>>;
  /**
   * Repositories the user's GitHub connection can see (GitHub App user token:
   * every installation's repositories), newest push first, filtered by a
   * case-insensitive substring of `fullName`. The vault calls GitHub itself;
   * the token never leaves it. Users only (runners use their own grant).
   * `not_found` when GitHub isn't connected.
   */
  githubRepos(caller: VaultCaller, query?: string): Promise<VaultResult<readonly GithubRepoView[]>>;
  /**
   * Branch names of `repo` (`owner/name`) through the user's GitHub
   * connection, for picking the branch a new Cloud session starts from.
   * Users only. `not_found` when GitHub isn't connected or can't see it.
   */
  githubBranches(caller: VaultCaller, repo: string): Promise<VaultResult<readonly string[]>>;
  /** Every stored login of `provider` (users only). */
  accounts(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<readonly VaultAccountView[]>>;
  /** Make `slot` the login grants come from; `null` = none (the engine then
   * falls through to the provider's API key). Users only. */
  activateAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>>;
  /** Delete one stored login. Forgetting the active one leaves none active.
   * Users only. */
  forgetAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string
  ): Promise<VaultResult<readonly VaultAccountView[]>>;
  /**
   * Delete every stored login of the retired subscription providers
   * (`RETIRED_PROVIDERS`) for the caller. Idempotent, only ever removes, and
   * never touches GitHub or API keys. Users only; allowed behind the per-user
   * kill switch, like every call that only removes.
   */
  purgeRetired(caller: VaultCaller): Promise<VaultResult<PurgeRetiredView>>;
  /**
   * Delete everything kept for the caller, whose account is being deleted:
   * every credential (a sign-in at a Cloud provider is ended there too), the
   * enrolled devices and the audit log. Idempotent. Users only; allowed behind
   * the per-user kill switch, which goes with the rest.
   */
  forgetPerson(caller: VaultCaller): Promise<VaultResult<null>>;
  /**
   * The GitHub user (numeric id and login) of the caller's GitHub connection,
   * asked of GitHub with the stored token. Users only. `not_found` when
   * GitHub isn't connected. For the Halterio bot's link (halterio-bot.md §11.5).
   */
  githubIdentity(caller: VaultCaller): Promise<VaultResult<GithubIdentityView>>;
  /**
   * Seal a secret the edge itself keeps (the Halterio bot's Linear app
   * tokens) under the KEK, so it never sits in the edge's storage in the
   * clear. `purpose` names the slot and is bound in as the AAD: an envelope
   * opens only under the purpose it was sealed for. No caller: the edge acts
   * for itself, not for a person.
   */
  sealSystem(purpose: string, plaintext: string): Promise<VaultResult<string>>;
  openSystem(purpose: string, envelope: string): Promise<VaultResult<OpenedSystemSecret>>;
  /**
   * An installation token for the Halterio bot's replies in one repository
   * (`owner/name`) of `installationId`: issues and pull requests write,
   * nothing of the code. The installation comes from a GitHub-signed webhook
   * the edge verified. No caller: it acts as the App.
   */
  botGithubToken(installationId: number, repository: string): Promise<VaultResult<BotGithubToken>>;
}
