/**
 * The vault's authorization layer: every `VaultRpc` method, as plain code over
 * an `Env`, so tests can drive it with any env (kill switches) and VaultApi
 * stays a thin WorkerEntrypoint shell.
 *
 * Order of checks for every call:
 * 1. Global kill switch (`VAULT_DISABLED=1`) → `disabled` 503, before anything
 *    else is even parsed.
 * 2. Caller shape; `runner` callers may ONLY call `grant`, and only for their
 *    own device (the runner JWT's `dev` claim).
 * 3. Per-user kill switch → `disabled` 403 for everything that reads the vault
 *    or adds access. Calls that only REMOVE access (revoke, disconnect) and the
 *    switch itself stay available, so a user who pulled the switch can still
 *    clean up and switch it back.
 * 4. Grants additionally need: a runner caller asking for its own device, a
 *    Cloud device (kind `cloud`) enrolled + not revoked (nor its parent),
 *    a valid fresh signature (VaultDevices), the device OR its parent ∈
 *    authorizedDevices, status connected (VaultAccount).
 *
 * Subscription logins (`RETIRED_PROVIDERS`) are refused everywhere; what an
 * earlier vault stored of them is deleted by `purgeRetired` — explicitly
 * (the edge's cron sweeps every Cloud user once) and on a user's first
 * `status` after the upgrade.
 */
import {
  COMPUTE_PROVIDERS,
  RETIRED_PROVIDERS,
  VAULT_PROVIDERS,
  type ComputeRpc,
  type PurgeRetiredView,
  type BotGithubToken,
  type GithubIdentityView,
  type OpenedSystemSecret,
  type EnrollDeviceRequest,
  type GithubDevicePoll,
  type GithubDeviceStart,
  type GithubRepoView,
  type Grant,
  type GrantRequest,
  type PutCredentialRequest,
  type VaultCaller,
  type VaultConnectionView,
  type VaultProviderId,
  type VaultResult,
  type VaultRpc,
  type VaultStatusView,
  type VaultAccountView
} from "./api";
import type { AuditEntry } from "./devices";
import type { Env } from "./env";
import { accountStub, computeStub, devicesStub } from "./names";
import { REPLY_PERMISSIONS, appJwt, installUrl, isRepoFullName, mintInstallationToken } from "./providers/github-app";
import { loadKeyring, open, seal, UnknownKeyError, VaultUnavailable } from "./crypto";
import { fail, ok, type VaultFailure } from "./result";
import { isCaller, isFlowId, isGrantRequest, isId, isProvider, parseDeviceList } from "./validate";

/** The refusal for a retired provider: says where sign-in happens now. */
export const RETIRED_MESSAGE =
  "Claude and ChatGPT logins are no longer stored in the vault: sign in on the machine where the agent runs, or store an API key";

const isRetiredProvider = (value: unknown): boolean =>
  typeof value === "string" && (RETIRED_PROVIDERS as readonly string[]).includes(value);

/** A system secret's slot name, e.g. `bot:linear:<organization id>`. */
const PURPOSE_RE = /^[A-Za-z0-9:._-]{1,200}$/;
const isPurpose = (value: unknown): value is string => typeof value === "string" && PURPOSE_RE.test(value);
/** The edge's own secrets are tokens, a few KB at most. */
const MAX_SYSTEM_SECRET = 16 * 1024;
/** Bound into every system envelope; no user id has this shape (it has `|`
 * where a person's AAD has their id). */
export const systemAad = (purpose: string): string => `system|${purpose}`;

/** Everything but the compute class, which is compute-vault.ts. */
export class Vault implements Omit<VaultRpc, keyof ComputeRpc> {
  constructor(private readonly env: Env) {}

  status(caller: VaultCaller): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      await this.purgeRetiredOnce(userId, caller.orgId);
      return this.view(userId);
    });
  }

  putCredential(
    caller: VaultCaller,
    provider: VaultProviderId,
    request: PutCredentialRequest
  ): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (isRetiredProvider(provider)) return fail("bad_request", RETIRED_MESSAGE);
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (provider === "github") return fail("bad_request", "github connects through the device flow");
      const material = (request as Partial<PutCredentialRequest> | null)?.material;
      if (typeof material !== "object" || material === null) return fail("bad_request", "material is required");
      const devices = parseDeviceList(request.authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const put = await accountStub(this.env, userId, provider).put(userId, provider, material, devices);
      if (!put.ok) return put;
      await this.audit(userId, { event: "upload", orgId: caller.orgId, provider, detail: `devices=${devices.length}` });
      return this.view(userId);
    });
  }

  authorize(
    caller: VaultCaller,
    provider: VaultProviderId,
    authorizedDevices: readonly string[]
  ): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const devices = parseDeviceList(authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, provider).authorize(userId, provider, devices);
      if (!result.ok) return result;
      await this.audit(userId, { event: "authorize", orgId: caller.orgId, provider, detail: devices.join(",") });
      return this.view(userId);
    });
  }

  disconnect(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const result = await accountStub(this.env, userId, provider).disconnect(userId, provider);
      if (!result.ok) return result;
      if (result.value.removed) await this.audit(userId, { event: "disconnect", orgId: caller.orgId, provider });
      return this.view(userId);
    });
  }

  enrollDevice(caller: VaultCaller, request: EnrollDeviceRequest): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      const body = request as Partial<EnrollDeviceRequest> | null;
      if (!body || !isId(body.deviceId) || (body.kind !== "laptop" && body.kind !== "cloud") || typeof body.publicKey !== "string") {
        return fail("bad_request", "expected {deviceId, kind: laptop|cloud, publicKey, parentId?}");
      }
      if (body.parentId !== undefined && !isId(body.parentId)) return fail("bad_request", "malformed parentId");
      const result = await devicesStub(this.env, userId).enroll(userId, caller.orgId, {
        deviceId: body.deviceId,
        kind: body.kind,
        publicKey: body.publicKey,
        ...(body.parentId !== undefined ? { parentId: body.parentId } : {})
      });
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  revokeDevice(caller: VaultCaller, deviceId: string): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (!isId(deviceId)) return fail("bad_request", "malformed deviceId");
      const result = await devicesStub(this.env, userId).revoke(userId, caller.orgId, deviceId);
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  setDisabled(caller: VaultCaller, disabled: boolean): Promise<VaultResult<VaultStatusView>> {
    return this.run(caller, {}, async (userId) => {
      if (typeof disabled !== "boolean") return fail("bad_request", "disabled must be a boolean");
      const result = await devicesStub(this.env, userId).setDisabled(userId, caller.orgId, disabled);
      if (!result.ok) return result;
      return this.view(userId);
    });
  }

  grant(caller: VaultCaller, request: GrantRequest): Promise<VaultResult<Grant>> {
    return this.run(caller, { runner: true }, async (userId) => {
      if (isRetiredProvider((request as Partial<GrantRequest> | null)?.provider)) {
        return fail("bad_request", RETIRED_MESSAGE);
      }
      if (!isGrantRequest(request)) return fail("bad_request", "expected {provider, deviceId, ts, sig, repo?}");
      // A GitHub grant is an App installation token, and the repository
      // names which installation. Checked before the signature so the
      // device's `ts` isn't spent on a request that can't succeed.
      if (request.provider === "github" && request.repo === undefined) {
        return fail("bad_request", "github grants need the repository (owner/name) they are for");
      }
      // Grants go to Cloud devices only, asked with their own runner token: a
      // user token (an XSS, a stolen phone) draws nothing (C-01).
      if (caller.kind !== "runner") {
        return fail("forbidden", "grants are only for Cloud devices, asked with their runner token");
      }
      if (caller.deviceId !== request.deviceId) {
        return fail("forbidden", "runners may only request grants for their own device");
      }
      const devices = devicesStub(this.env, userId);
      // Also enforces the per-user kill switch and parent revocation, and
      // spends the `ts`.
      const verified = await devices.verifyGrant(userId, caller.orgId, {
        provider: request.provider,
        deviceId: request.deviceId,
        ts: request.ts,
        sig: request.sig,
        ...(request.repo !== undefined ? { repo: request.repo } : {}),
        ...(request.repoSig !== undefined ? { repoSig: request.repoSig } : {})
      });
      if (!verified.ok) return verified;
      const grant = await accountStub(this.env, userId, request.provider).grant(
        userId,
        request.provider,
        request.deviceId,
        verified.value.parentId,
        request.repo
      );
      await this.audit(userId, {
        event: grant.ok ? "grant" : "grant_denied",
        orgId: caller.orgId,
        deviceId: request.deviceId,
        provider: request.provider,
        detail: [grant.ok ? `generation ${grant.value.generation}` : grant.error, request.repo]
          .filter(Boolean)
          .join(" ")
      });
      return grant;
    });
  }

  githubDeviceStart(caller: VaultCaller, authorizedDevices: readonly string[]): Promise<VaultResult<GithubDeviceStart>> {
    return this.run(caller, {}, async (userId) => {
      const devices = parseDeviceList(authorizedDevices);
      if (!devices) return fail("bad_request", "authorizedDevices must be a list of device ids");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubStart(userId, devices);
    });
  }

  githubDevicePoll(caller: VaultCaller, flowId: string): Promise<VaultResult<GithubDevicePoll>> {
    return this.run(caller, {}, async (userId) => {
      if (!isFlowId(flowId)) return fail("not_found", "no such GitHub device flow");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, "github").githubPoll(userId, flowId);
      if (result.ok && result.value.state === "connected") {
        await this.audit(userId, { event: "github_connect", orgId: caller.orgId, provider: "github" });
      }
      return result;
    });
  }

  /** The repositories the user's GitHub connection reaches (users only), for
   * the add-project flow. Metadata only — the token stays in the vault. */
  githubRepos(caller: VaultCaller, query?: string): Promise<VaultResult<readonly GithubRepoView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (query !== undefined && (typeof query !== "string" || query.length > 200)) {
        return fail("bad_request", "query must be a string of at most 200 characters");
      }
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubRepos(userId, query);
    });
  }

  /** Branch names of `repo` (users only), for a new session's base branch. */
  githubBranches(caller: VaultCaller, repo: string): Promise<VaultResult<readonly string[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isRepoFullName(repo)) return fail("bad_request", "repo must be owner/name");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubBranches(userId, repo);
    });
  }

  /** Every stored login of `provider` (users only). */
  accounts(caller: VaultCaller, provider: VaultProviderId): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, provider).accounts(userId, provider);
    });
  }

  /** Pick the login grants come from (`null` = none). Users only. */
  activateAccount(
    caller: VaultCaller,
    provider: VaultProviderId,
    slot: string | null
  ): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (slot !== null && !isId(slot)) return fail("bad_request", "malformed account id");
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      const result = await accountStub(this.env, userId, provider).activate(userId, provider, slot);
      if (result.ok) {
        await this.audit(userId, { event: "activate", orgId: caller.orgId, provider, detail: slot ?? "none" });
      }
      return result;
    });
  }

  /** Delete one stored login. Only removes access, so it stays available
   * behind the per-user kill switch. */
  forgetAccount(caller: VaultCaller, provider: VaultProviderId, slot: string): Promise<VaultResult<readonly VaultAccountView[]>> {
    return this.run(caller, {}, async (userId) => {
      if (!isProvider(provider)) return fail("bad_request", "unknown provider");
      if (!isId(slot)) return fail("bad_request", "malformed account id");
      const result = await accountStub(this.env, userId, provider).forget(userId, provider, slot);
      if (!result.ok) return result;
      if (result.value.removed) await this.audit(userId, { event: "forget", orgId: caller.orgId, provider, detail: slot });
      return { ok: true as const, value: result.value.accounts };
    });
  }

  /** Delete what an earlier vault stored of the caller's subscription
   * logins (users only). Only removes, so it stays available behind the
   * per-user kill switch. */
  purgeRetired(caller: VaultCaller): Promise<VaultResult<PurgeRetiredView>> {
    return this.run(caller, {}, async (userId) => {
      const removed = await this.purgeAll(userId, caller.orgId);
      if (!removed.ok) return removed;
      const marked = await devicesStub(this.env, userId).markRetiredPurged(userId);
      if (!marked.ok) return marked;
      return ok({ removed: removed.value });
    });
  }

  /** Everything of a deleted account's. The devices last: the others write
   * to its log. */
  forgetPerson(caller: VaultCaller): Promise<VaultResult<null>> {
    return this.run(caller, {}, async (userId) => {
      const results = await Promise.all([
        ...COMPUTE_PROVIDERS.map((provider) => computeStub(this.env, userId, provider).purge(userId, provider)),
        ...[...VAULT_PROVIDERS, ...RETIRED_PROVIDERS].map((provider) => accountStub(this.env, userId, provider).purge(userId, provider))
      ]);
      const failed = results.find((result) => !result.ok);
      if (failed && !failed.ok) return failed;
      const devices = await devicesStub(this.env, userId).purge(userId);
      if (devices.ok) console.log(JSON.stringify({ event: "vault.forget_person" }));
      return devices;
    });
  }

  githubIdentity(caller: VaultCaller): Promise<VaultResult<GithubIdentityView>> {
    return this.run(caller, {}, async (userId) => {
      const disabled = await this.userDisabled(userId);
      if (disabled) return disabled;
      return accountStub(this.env, userId, "github").githubIdentity(userId);
    });
  }

  // ── the edge's own secrets and the bot's replies (no person calls these) ──

  async sealSystem(purpose: string, plaintext: string): Promise<VaultResult<string>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!isPurpose(purpose) || typeof plaintext !== "string" || plaintext.length > MAX_SYSTEM_SECRET) {
      return fail("bad_request", "bad purpose or secret");
    }
    return this.system(async () => ok(await seal(await loadKeyring(this.env), plaintext, systemAad(purpose))));
  }

  async openSystem(purpose: string, envelope: string): Promise<VaultResult<OpenedSystemSecret>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!isPurpose(purpose) || typeof envelope !== "string" || envelope.length > 4 * MAX_SYSTEM_SECRET) {
      return fail("bad_request", "bad purpose or envelope");
    }
    return this.system(async () => {
      const keyring = await loadKeyring(this.env);
      let opened;
      try {
        opened = await open(keyring, envelope, systemAad(purpose));
      } catch (error) {
        if (error instanceof VaultUnavailable || error instanceof UnknownKeyError) throw error;
        return fail("bad_request", "the envelope doesn't open under this purpose");
      }
      return ok({
        plaintext: opened.plaintext,
        ...(opened.rewrap ? { resealed: await seal(keyring, opened.plaintext, systemAad(purpose)) } : {})
      });
    });
  }

  async botGithubToken(installationId: number, repository: string): Promise<VaultResult<BotGithubToken>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!Number.isSafeInteger(installationId) || installationId <= 0 || !isRepoFullName(repository)) {
      return fail("bad_request", "bad installation or repository");
    }
    const clientId = this.env.GITHUB_APP_CLIENT_ID;
    const pem = this.env.GITHUB_APP_PRIVATE_KEY;
    if (!clientId || !pem) return fail("unavailable", "GitHub App installation tokens are not configured");
    return this.system(async () => {
      let jwt: string;
      try {
        jwt = await appJwt(clientId, pem, Date.now());
      } catch {
        return fail("unavailable", "the GitHub App private key is unusable");
      }
      const name = repository.slice(repository.indexOf("/") + 1);
      const minted = await mintInstallationToken(
        jwt,
        installationId,
        { repository: name, readOnly: false, permissions: REPLY_PERMISSIONS },
        (input, init) => fetch(input, init)
      );
      switch (minted.kind) {
        case "gone":
          return fail("not_found", "the Halterio GitHub App isn't installed there any more");
        case "rejected":
          console.error(JSON.stringify({ event: "vault.github.app_rejected", reason: minted.reason }));
          return fail("unavailable", `GitHub refused the App's credentials (${minted.reason})`);
        case "failed":
          return fail("upstream", `GitHub installation token failed: ${minted.reason}`);
        case "ok":
          console.log(JSON.stringify({ event: "vault.github.bot_token", installationId }));
          return ok({ token: minted.token, expiresAt: minted.expiresAt });
      }
    });
  }

  // ── internals ────────────────────────────────────────────────────────────

  /** A system call's last-resort catch, as `run` has for a person's. */
  private async system<T>(body: () => Promise<VaultResult<T>>): Promise<VaultResult<T>> {
    try {
      return await body();
    } catch (error) {
      if (error instanceof VaultUnavailable) return fail("unavailable", error.message);
      console.error(
        JSON.stringify({ event: "vault.error", message: error instanceof Error ? error.message : String(error) })
      );
      return fail("unavailable", "internal vault error", 500);
    }
  }

  /** Steps 1–2 of the check order, plus a last-resort catch so a bug answers
   * `unavailable` instead of throwing across the service binding. */
  private async run<T>(
    caller: VaultCaller,
    options: { readonly runner?: boolean },
    body: (userId: string) => Promise<VaultResult<T>>
  ): Promise<VaultResult<T>> {
    if (this.env.VAULT_DISABLED === "1") return fail("disabled", "the vault is disabled", 503);
    if (!isCaller(caller)) return fail("bad_request", "malformed caller identity");
    if (caller.kind === "runner" && !options.runner) {
      return fail("forbidden", "runner tokens may only request grants");
    }
    try {
      return await body(caller.userId);
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.error", message: error instanceof Error ? error.message : String(error) })
      );
      return fail("unavailable", "internal vault error", 500);
    }
  }

  /** Every retired provider's object for `userId`, emptied; the number of
   * logins they held. Audited per provider that held any. */
  private async purgeAll(userId: string, orgId: string): Promise<VaultResult<number>> {
    let total = 0;
    for (const provider of RETIRED_PROVIDERS) {
      const result = await accountStub(this.env, userId, provider).purgeRetired(userId, provider);
      if (!result.ok) return result;
      if (result.value.removed > 0) {
        total += result.value.removed;
        await this.audit(userId, { event: "purge_retired", orgId, provider, detail: `logins=${result.value.removed}` });
        console.log(JSON.stringify({ event: "vault.purge_retired", provider, removed: result.value.removed }));
      }
    }
    return ok(total);
  }

  /** `purgeRetired` on a user's first `status` after the upgrade (a flag in
   * their devices object makes it once). A failure is logged and retried on
   * the next `status`; it never fails the call. */
  private async purgeRetiredOnce(userId: string, orgId: string): Promise<void> {
    try {
      const devices = devicesStub(this.env, userId);
      const done = await devices.retiredPurged(userId);
      if (!done.ok || done.value) return;
      const removed = await this.purgeAll(userId, orgId);
      if (removed.ok) await devices.markRetiredPurged(userId);
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.purge_retired.error", message: error instanceof Error ? error.message : String(error) })
      );
    }
  }

  private async userDisabled(userId: string): Promise<VaultFailure | undefined> {
    const result = await devicesStub(this.env, userId).isDisabled(userId);
    if (!result.ok) return result;
    return result.value ? fail("disabled", "the vault is disabled for this user", 403) : undefined;
  }

  private async view(userId: string): Promise<VaultResult<VaultStatusView>> {
    const [snapshot, ...views] = await Promise.all([
      devicesStub(this.env, userId).snapshot(userId),
      ...VAULT_PROVIDERS.map((provider) => accountStub(this.env, userId, provider).view(userId, provider))
    ]);
    if (!snapshot.ok) return snapshot;
    const connections: VaultConnectionView[] = [];
    for (const view of views) {
      if (!view.ok) return view;
      if (view.value) connections.push(view.value);
    }
    const slug = this.env.GITHUB_APP_SLUG;
    return ok({
      connections,
      devices: snapshot.value.devices,
      available: true,
      ...(slug ? { githubInstallUrl: installUrl(slug) } : {})
    });
  }

  private async audit(userId: string, entry: AuditEntry): Promise<void> {
    try {
      await devicesStub(this.env, userId).audit(userId, entry);
    } catch (error) {
      console.error(
        JSON.stringify({ event: "vault.audit.error", message: error instanceof Error ? error.message : String(error) })
      );
    }
  }
}
