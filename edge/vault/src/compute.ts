/**
 * VaultCompute — one Durable Object per (person, Cloud provider),
 * `compute1/{userId}/{provider}`: the credential of the person's own account
 * there (docs/design/cloud-providers.md §3), a pasted key or OAuth tokens.
 *
 * One credential per organization is in use at a time: Cloud is per
 * organization (`cloud1/{org}/{user}`), so connecting an account in one never
 * swaps the account another's machines run in. A credential is stored as a
 * *candidate* first; the edge checks it with the provider and commits it
 * under a connection id, which changes with the account. Leases name that
 * id, so a machine of an account that is no longer connected is refused
 * rather than looked up with another account's credential.
 *
 * Refresh tokens rotate and must never be used twice, so all refreshes of a
 * credential go through `refreshing`, as in VaultAccount: one in flight, and
 * the new tokens are persisted (as the next generation) before anyone gets
 * the access token. A lost answer is retried with the same refresh token at
 * once, which Boat allows for a minute.
 *
 * Access tokens leave only in `lease` replies. Nothing here logs, returns in
 * an error, or audits a secret.
 */
import { DurableObject } from "cloudflare:workers";
import type { ComputeCandidate, ComputeLease, ComputeLeaseRequest, ComputeProviderId, VaultResult } from "./api";
import { loadKeyring, openJson, seal, sealJson, VaultUnavailable, type Keyring } from "./crypto";
import type { AuditEntry } from "./devices";
import { randomId } from "./encoding";
import type { Env } from "./env";
import { devicesStub } from "./names";
import { COMPUTE_OAUTH, refreshTokens, revokeTokens, type OauthTokens, type TokenOutcome } from "./providers/compute-oauth";
import type { FetchFn } from "./providers/types";
import { fail, ok, type VaultFailure } from "./result";

/** A leased token is good for at least this long. */
export const LEASE_MIN_MS = 5 * 60_000;
/** A candidate nobody committed is deleted after this. */
export const CANDIDATE_TTL_MS = 15 * 60_000;
/** One refresh and its retries stay well inside the minute Boat allows. */
const REFRESH_TRIES = 3;
/** Organizations one person has a connection in; bounds the object. */
const MAX_CREDENTIALS = 50;

type Secret = { readonly kind: "key"; readonly key: string } | ({ readonly kind: "browser" } & OauthTokens);

type Row = {
  id: string;
  org_id: string;
  /** Null while it is a candidate. */
  connection_id: string | null;
  /** Whose sign-in at the provider it is; null while nobody said. */
  sign_in: string | null;
  kind: string;
  status: string;
  generation: number;
  envelope: string;
  created_at: number;
};

type Refreshed = { readonly kind: "ok" } | { readonly kind: "invalid" } | { readonly kind: "failed"; readonly reason: string };

export class VaultCompute extends DurableObject<Env> {
  private readonly sql: SqlStorage;
  /** Resolved at call time so tests can stub the global `fetch`. */
  private readonly fetchFn: FetchFn = (input, init) => fetch(input, init);
  private readonly refreshing = new Map<string, Promise<Refreshed>>();

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    this.sql = ctx.storage.sql;
    this.sql.exec("CREATE TABLE IF NOT EXISTS meta (key TEXT PRIMARY KEY, value TEXT NOT NULL)");
    this.sql.exec(
      `CREATE TABLE IF NOT EXISTS credentials (
        id TEXT PRIMARY KEY,
        org_id TEXT NOT NULL,
        connection_id TEXT,
        sign_in TEXT,
        kind TEXT NOT NULL,
        status TEXT NOT NULL,
        generation INTEGER NOT NULL,
        envelope TEXT NOT NULL,
        created_at INTEGER NOT NULL
      )`
    );
  }

  /** Store `secret` as a candidate of `orgId`. */
  put(userId: string, provider: ComputeProviderId, orgId: string, secret: Secret): Promise<VaultResult<ComputeCandidate>> {
    return this.guard(userId, provider, async () => {
      if (this.rows().length >= MAX_CREDENTIALS) return fail("bad_request", "Too many connections.");
      const keyring = await this.keyring();
      const id = `cr-${randomId(16)}`;
      const generation = this.nextGeneration();
      const envelope = await sealJson(keyring, secret, this.aad(orgId, id, generation));
      const now = Date.now();
      this.sql.exec(
        `INSERT INTO credentials (id, org_id, connection_id, kind, status, generation, envelope, created_at)
         VALUES (?, ?, NULL, ?, 'connected', ?, ?, ?)`,
        id,
        orgId,
        secret.kind,
        generation,
        envelope,
        now
      );
      await this.ctx.storage.setAlarm(now + CANDIDATE_TTL_MS);
      return ok({ credentialId: id });
    });
  }

  commit(
    userId: string,
    provider: ComputeProviderId,
    orgId: string,
    credentialId: string,
    connectionId: string,
    signIn?: string
  ): Promise<VaultResult<null>> {
    return this.guard(userId, provider, async () => {
      const row = this.find(orgId, credentialId);
      if (!row) return fail("not_found", "That sign-in has expired. Connect again.");
      const replaced = this.rows().filter((r) => r.org_id === orgId && r.connection_id !== null && r.id !== row.id);
      const secrets = await Promise.all(replaced.map((r) => this.openOrNone(r)));
      this.ctx.storage.transactionSync(() => {
        for (const old of replaced) this.sql.exec("DELETE FROM credentials WHERE id = ?", old.id);
        this.sql.exec("UPDATE credentials SET connection_id = ?, sign_in = ? WHERE id = ?", connectionId, signIn ?? null, row.id);
      });
      for (const [i, old] of replaced.entries()) await this.revoke(old, secrets[i]);
      await this.audit({ event: "compute_connect", orgId, provider, detail: row.kind });
      return ok(null);
    });
  }

  lease(
    userId: string,
    provider: ComputeProviderId,
    orgId: string,
    request: ComputeLeaseRequest
  ): Promise<VaultResult<ComputeLease>> {
    return this.guard(userId, provider, async () => {
      let refreshed = false;
      // A pass repeats only when another write (a refresh, a new sign-in, a
      // disconnect) landed during an await.
      for (let pass = 0; pass < 4; pass++) {
        const row = this.find(orgId, request.connectionId);
        if (!row) return fail("not_found", "That account isn’t connected.");
        if (row.status !== "connected") return fail("needs_reconnect", "The provider ended the connection.");
        const secret = await this.open(row);
        if (this.byId(row.id)?.generation !== row.generation) continue;
        const lease = (): VaultResult<ComputeLease> =>
          ok({
            token: secret.kind === "key" ? secret.key : secret.accessToken,
            kind: secret.kind,
            generation: row.generation,
            ...(secret.kind === "browser" && secret.expiresAt !== undefined ? { expiresAt: secret.expiresAt } : {})
          });
        if (secret.kind === "key" || refreshed) return lease();
        const now = Date.now();
        // Refused with a token someone already replaced: hand out the new one.
        const refused = request.fresh === true && row.generation <= (request.generation ?? row.generation);
        const due = secret.expiresAt !== undefined && secret.expiresAt - now < LEASE_MIN_MS;
        if (!refused && !due) return lease();
        const done = await this.refreshOnce(row, secret);
        if (done.kind === "ok") {
          refreshed = true;
          continue;
        }
        if (done.kind === "invalid") return fail("needs_reconnect", "The provider ended the connection.");
        // The provider's sign-in is down: a token with minutes left still works.
        if (!refused && secret.expiresAt !== undefined && secret.expiresAt > Date.now()) return lease();
        return fail("upstream", "The provider’s sign-in didn’t answer.");
      }
      return fail("unavailable", "The connection changed just now. Try again.");
    });
  }

  /** Delete by connection or candidate id, then revoke at the provider. */
  disconnect(userId: string, provider: ComputeProviderId, orgId: string, id: string): Promise<VaultResult<null>> {
    return this.guard(userId, provider, async () => {
      const found = this.find(orgId, id);
      if (!found) return ok(null);
      // A refresh in flight would otherwise leave its new tokens unrevoked.
      await this.refreshing.get(found.id);
      const row = this.byId(found.id);
      if (!row) return ok(null);
      const secret = await this.openOrNone(row);
      this.sql.exec("DELETE FROM credentials WHERE id = ?", row.id);
      await this.revoke(row, secret);
      if (row.connection_id !== null) await this.audit({ event: "compute_disconnect", orgId, provider });
      return ok(null);
    });
  }

  /** Delete everything, and end every sign-in at the provider: the account is
   * being deleted. */
  async purge(userId: string, provider: ComputeProviderId): Promise<VaultResult<null>> {
    // A second purge in the same instance finds no tables at all.
    if (this.sql.exec("SELECT 1 FROM sqlite_master WHERE type = 'table' AND name = 'meta'").toArray().length === 0) return ok(null);
    return this.guard(userId, provider, async () => {
      // A refresh in flight would otherwise leave its new tokens unrevoked.
      await Promise.all(this.refreshing.values());
      for (const row of this.rows()) await this.endGrant(await this.openOrNone(row));
      await this.ctx.storage.deleteAlarm();
      await this.ctx.storage.deleteAll();
      return ok(null);
    });
  }

  /** Candidates nobody committed. */
  override async alarm(): Promise<void> {
    const cutoff = Date.now() - CANDIDATE_TTL_MS;
    this.sql.exec("DELETE FROM credentials WHERE connection_id IS NULL AND created_at <= ?", cutoff);
    const next = this.sql
      .exec<{ at: number | null }>("SELECT MIN(created_at) AS at FROM credentials WHERE connection_id IS NULL")
      .toArray()[0]?.at;
    if (typeof next === "number") await this.ctx.storage.setAlarm(next + CANDIDATE_TTL_MS);
  }

  // ── internals ────────────────────────────────────────────────────────────

  private refreshOnce(row: Row, secret: Extract<Secret, { kind: "browser" }>): Promise<Refreshed> {
    const inflight = this.refreshing.get(row.id);
    if (inflight) return inflight;
    const run = this.runRefresh(row, secret).finally(() => {
      if (this.refreshing.get(row.id) === run) this.refreshing.delete(row.id);
    });
    this.refreshing.set(row.id, run);
    return run;
  }

  private async runRefresh(row: Row, secret: Extract<Secret, { kind: "browser" }>): Promise<Refreshed> {
    const provider = this.provider;
    const config = COMPUTE_OAUTH[provider];
    const app = config?.client(this.env);
    if (!config || !app) return { kind: "failed", reason: "browser sign-in is not configured" };
    if (!secret.refreshToken) return this.ended(row, "no refresh token");
    const keyring = await this.keyring();
    let outcome: TokenOutcome = { kind: "failed", reason: "not tried" };
    for (let attempt = 0; attempt < REFRESH_TRIES && outcome.kind === "failed"; attempt++) {
      outcome = await refreshTokens(config, app, secret.refreshToken, Date.now(), this.fetchFn);
    }
    if (outcome.kind === "failed") {
      console.warn(JSON.stringify({ event: "vault.compute.refresh", provider, ok: false, reason: outcome.reason }));
      await this.audit({ event: "compute_refresh_failed", orgId: row.org_id, provider, detail: outcome.reason });
      return outcome;
    }
    if (outcome.kind === "invalid") return this.ended(row, outcome.reason);
    const tokens: Secret = {
      kind: "browser",
      ...outcome.tokens,
      // Railway may answer without a new one; the last is then still good.
      refreshToken: outcome.tokens.refreshToken ?? secret.refreshToken
    };
    const stored = await this.ctx.blockConcurrencyWhile(async () => {
      if (this.byId(row.id)?.generation !== row.generation) return false;
      const generation = this.nextGeneration();
      const envelope = await sealJson(keyring, tokens, this.aad(row.org_id, row.id, generation));
      this.sql.exec("UPDATE credentials SET generation = ?, envelope = ? WHERE id = ?", generation, envelope, row.id);
      return true;
    });
    // Disconnected meanwhile: the new tokens must not outlive it.
    if (!stored) await this.revoke(row, tokens);
    console.log(JSON.stringify({ event: "vault.compute.refresh", provider, ok: true }));
    return { kind: "ok" };
  }

  /** The provider says the grant is gone: no more leases until the person
   * connects again. */
  private async ended(row: Row, reason: string): Promise<Refreshed> {
    this.sql.exec(
      "UPDATE credentials SET status = 'needs_reconnect' WHERE id = ? AND generation = ?",
      row.id,
      row.generation
    );
    console.warn(JSON.stringify({ event: "vault.compute.refresh", provider: this.provider, ok: false, reason }));
    await this.audit({ event: "compute_refresh_failed", orgId: row.org_id, provider: this.provider, detail: reason });
    return { kind: "invalid" };
  }

  /**
   * End a deleted credential's grant, unless one still kept here may live on
   * the same: the account signed in again, or connected in another
   * organization. Then it is only forgotten.
   */
  private async revoke(row: Row, secret: Secret | undefined): Promise<void> {
    const shared = this.rows().some(
      (other) => other.kind === "browser" && other.id !== row.id && (other.sign_in === null || row.sign_in === null || other.sign_in === row.sign_in)
    );
    if (!shared) await this.endGrant(secret);
  }

  private async endGrant(secret: Secret | undefined): Promise<void> {
    if (secret?.kind !== "browser" || !secret.refreshToken) return;
    const config = COMPUTE_OAUTH[this.provider];
    const app = config?.client(this.env);
    if (!config?.revokeUrl || !app) return;
    const done = await revokeTokens(config, app, secret.refreshToken, this.fetchFn);
    console.log(JSON.stringify({ event: "vault.compute.revoke", provider: this.provider, ok: done }));
  }

  private userId = "";
  private provider: ComputeProviderId = "fake";

  /** Pin the object to its (person, provider), and turn anything thrown into
   * a refusal that carries no secret. */
  private async guard<T>(
    userId: string,
    provider: ComputeProviderId,
    run: () => Promise<VaultResult<T>>
  ): Promise<VaultResult<T>> {
    const slot = `${userId}/${provider}`;
    const pinned = this.getMeta("slot");
    if (pinned === undefined) this.setMeta("slot", slot);
    else if (pinned !== slot) return fail("forbidden", "vault object belongs to another slot");
    this.userId = userId;
    this.provider = provider;
    try {
      return await run();
    } catch (error) {
      const message = error instanceof VaultUnavailable ? error.message : "internal vault error";
      console.error(JSON.stringify({ event: "vault.compute.error", provider, message, name: (error as Error)?.name }));
      return fail("unavailable", message) as VaultFailure;
    }
  }

  private async open(row: Row): Promise<Secret> {
    const keyring = await this.keyring();
    const aad = this.aad(row.org_id, row.id, row.generation);
    const { value, opened } = await openJson<Secret>(keyring, row.envelope, aad);
    if (opened.rewrap) {
      const envelope = await seal(keyring, opened.plaintext, aad);
      this.sql.exec(
        "UPDATE credentials SET envelope = ? WHERE id = ? AND generation = ? AND envelope = ?",
        envelope,
        row.id,
        row.generation,
        row.envelope
      );
    }
    return value;
  }

  /** For a credential being deleted: one that can't be read still goes. */
  private async openOrNone(row: Row): Promise<Secret | undefined> {
    try {
      return await this.open(row);
    } catch {
      return undefined;
    }
  }

  private keyring(): Promise<Keyring> {
    return loadKeyring(this.env);
  }

  private aad(orgId: string, id: string, generation: number): string {
    return `${this.userId}|compute:${this.provider}|${orgId}|${id}|${generation}`;
  }

  private async audit(entry: AuditEntry): Promise<void> {
    try {
      await devicesStub(this.env, this.userId).audit(this.userId, entry);
    } catch {
      console.error(JSON.stringify({ event: "vault.audit.error" }));
    }
  }

  private rows(): Row[] {
    return this.sql.exec<Row>("SELECT * FROM credentials ORDER BY created_at, id").toArray();
  }

  private byId(id: string): Row | undefined {
    return this.sql.exec<Row>("SELECT * FROM credentials WHERE id = ?", id).toArray()[0];
  }

  /** The organization's credential with this connection or candidate id. */
  private find(orgId: string, id: string): Row | undefined {
    return this.sql
      .exec<Row>(
        "SELECT * FROM credentials WHERE org_id = ? AND (connection_id = ? OR (connection_id IS NULL AND id = ?))",
        orgId,
        id,
        id
      )
      .toArray()[0];
  }

  /** Counts across the object's credentials, so an AAD never repeats. */
  private nextGeneration(): number {
    const next = Number(this.getMeta("last_generation") ?? 0) + 1;
    this.setMeta("last_generation", String(next));
    return next;
  }

  private getMeta(key: string): string | undefined {
    return this.sql.exec<{ value: string }>("SELECT value FROM meta WHERE key = ?", key).toArray()[0]?.value;
  }

  private setMeta(key: string, value: string): void {
    this.sql.exec("INSERT INTO meta (key, value) VALUES (?, ?) ON CONFLICT(key) DO UPDATE SET value = excluded.value", key, value);
  }
}
