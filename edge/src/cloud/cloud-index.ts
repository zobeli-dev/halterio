/**
 * CloudIndex — ONE Durable Object (`index1`) listing every user who ever had
 * a Cloud device, so the hourly walk (cron.ts) finds them without scanning
 * DO storage.
 *
 * CloudAccount DOs register on enable, on every machine they make and on
 * delete with `{orgId, userId, deviceId, sandboxes: [{provider, sandboxId}]}`
 * (`sandboxes`: the new machine; hourly, all there are); entries are never
 * removed. The cron arms each account's alarm again, and once a day
 * compares what runs on Halterio's own Boat account against the known refs:
 * anything there that no user owns is an `orphan`, usually a crashed
 * provision.
 *
 * Writes are tiny and rare (a handful per user lifecycle), so a single
 * instance is not a hotspot.
 */
import { DurableObject } from "cloudflare:workers";
import type { Env } from "../env";
import type { SandboxRef } from "./ledger";

export const CLOUD_INDEX_NAME = "index1";

export interface CloudIndexEntry {
  readonly orgId: string;
  readonly userId: string;
}

export interface CloudOrphan {
  readonly provider: string;
  readonly sandboxId: string;
  readonly state: string;
  readonly firstSeenAt: number;
  readonly lastSeenAt: number;
}

export interface RegisterRequest {
  readonly orgId: string;
  readonly userId: string;
  readonly deviceId?: string;
  readonly sandboxes: readonly SandboxRef[];
}

export class CloudIndex extends DurableObject<Env> {
  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = ctx.storage.sql;
    sql.exec(`CREATE TABLE IF NOT EXISTS devices (
      org_id TEXT NOT NULL, user_id TEXT NOT NULL, device_id TEXT, updated_at INTEGER NOT NULL,
      PRIMARY KEY (org_id, user_id))`);
    sql.exec(`CREATE TABLE IF NOT EXISTS sandboxes (
      provider TEXT NOT NULL, sandbox_id TEXT NOT NULL, org_id TEXT NOT NULL, user_id TEXT NOT NULL,
      PRIMARY KEY (provider, sandbox_id))`);
    sql.exec(`CREATE TABLE IF NOT EXISTS orphans (
      provider TEXT NOT NULL, sandbox_id TEXT NOT NULL, state TEXT NOT NULL,
      first_seen_at INTEGER NOT NULL, last_seen_at INTEGER NOT NULL,
      PRIMARY KEY (provider, sandbox_id))`);
    sql.exec(`CREATE TABLE IF NOT EXISTS migrations (name TEXT PRIMARY KEY, done_at INTEGER NOT NULL, detail TEXT)`);
    // Outside calls (hooks.ts): which account a webhook belongs to.
    sql.exec(`CREATE TABLE IF NOT EXISTS hooks (
      hook_id TEXT PRIMARY KEY, org_id TEXT NOT NULL, user_id TEXT NOT NULL, updated_at INTEGER NOT NULL)`);
  }

  /** Bind a webhook to an account. False: another account has it. */
  bindHook(hookId: string, orgId: string, userId: string): boolean {
    const sql = this.ctx.storage.sql;
    const row = [...sql.exec("SELECT org_id, user_id FROM hooks WHERE hook_id = ?", hookId)][0];
    if (row && (row.org_id !== orgId || row.user_id !== userId)) return false;
    sql.exec(
      `INSERT INTO hooks (hook_id, org_id, user_id, updated_at) VALUES (?, ?, ?, ?)
       ON CONFLICT (hook_id) DO UPDATE SET updated_at = excluded.updated_at`,
      hookId,
      orgId,
      userId,
      Date.now()
    );
    return true;
  }

  /** Unbind a webhook, only from the account that has it. */
  unbindHook(hookId: string, orgId: string, userId: string): void {
    this.ctx.storage.sql.exec("DELETE FROM hooks WHERE hook_id = ? AND org_id = ? AND user_id = ?", hookId, orgId, userId);
  }

  /** The account a webhook belongs to, if any. */
  hookOwner(hookId: string): { orgId: string; userId: string } | undefined {
    const row = [...this.ctx.storage.sql.exec("SELECT org_id, user_id FROM hooks WHERE hook_id = ?", hookId)][0];
    return row ? { orgId: row.org_id as string, userId: row.user_id as string } : undefined;
  }

  /** Unbind every webhook of an account that is deleted. */
  forgetHooks(userId: string): void {
    this.ctx.storage.sql.exec("DELETE FROM hooks WHERE user_id = ?", userId);
  }

  /** The rest of an account that is deleted, once its Cloud is gone. */
  forgetPerson(userId: string): void {
    for (const table of ["hooks", "sandboxes", "devices"]) this.ctx.storage.sql.exec(`DELETE FROM ${table} WHERE user_id = ?`, userId);
  }

  /** The workspaces `userId` has Cloud in. */
  orgsOf(userId: string): string[] {
    return [...this.ctx.storage.sql.exec("SELECT org_id FROM devices WHERE user_id = ?", userId)].map((row) => row.org_id as string);
  }

  register(request: RegisterRequest): void {
    const sql = this.ctx.storage.sql;
    const now = Date.now();
    sql.exec(
      `INSERT INTO devices (org_id, user_id, device_id, updated_at) VALUES (?, ?, ?, ?)
       ON CONFLICT (org_id, user_id) DO UPDATE SET
         device_id = COALESCE(excluded.device_id, devices.device_id), updated_at = excluded.updated_at`,
      request.orgId,
      request.userId,
      request.deviceId ?? null,
      now
    );
    for (const ref of request.sandboxes) {
      sql.exec(
        "INSERT OR IGNORE INTO sandboxes (provider, sandbox_id, org_id, user_id) VALUES (?, ?, ?, ?)",
        ref.provider,
        ref.sandboxId,
        request.orgId,
        request.userId
      );
      // A sandbox flagged before its owner registered it (the create→register
      // window) is not an orphan after all.
      sql.exec("DELETE FROM orphans WHERE provider = ? AND sandbox_id = ?", ref.provider, ref.sandboxId);
    }
  }

  /** Whom the hourly walk visits. Without their machines: people make as many
   * as they like, and all of them together don't fit in memory. */
  accounts(): CloudIndexEntry[] {
    return [...this.ctx.storage.sql.exec("SELECT org_id, user_id FROM devices ORDER BY org_id, user_id")].map((row) => ({
      orgId: row.org_id as string,
      userId: row.user_id as string
    }));
  }

  /** Ids of every sandbox some user owns on `provider`. */
  knownSandboxes(provider: string): string[] {
    return [...this.ctx.storage.sql.exec("SELECT sandbox_id FROM sandboxes WHERE provider = ?", provider)].map(
      (row) => row.sandbox_id as string
    );
  }

  /** Record the orphans one scan found; returns the ones seen for the first time. */
  recordOrphans(found: readonly { provider: string; sandboxId: string; state: string }[], at: number): string[] {
    const sql = this.ctx.storage.sql;
    const fresh: string[] = [];
    for (const orphan of found) {
      const known = [
        ...sql.exec("SELECT 1 FROM sandboxes WHERE provider = ? AND sandbox_id = ?", orphan.provider, orphan.sandboxId)
      ];
      if (known.length > 0) continue;
      const existed = [
        ...sql.exec("SELECT 1 FROM orphans WHERE provider = ? AND sandbox_id = ?", orphan.provider, orphan.sandboxId)
      ];
      if (existed.length === 0) fresh.push(`${orphan.provider}/${orphan.sandboxId}`);
      sql.exec(
        `INSERT INTO orphans (provider, sandbox_id, state, first_seen_at, last_seen_at) VALUES (?, ?, ?, ?, ?)
         ON CONFLICT (provider, sandbox_id) DO UPDATE SET state = excluded.state, last_seen_at = excluded.last_seen_at`,
        orphan.provider,
        orphan.sandboxId,
        orphan.state,
        at,
        at
      );
    }
    return fresh;
  }

  orphans(): CloudOrphan[] {
    return [...this.ctx.storage.sql.exec("SELECT * FROM orphans ORDER BY first_seen_at")].map((row) => ({
      provider: row.provider as string,
      sandboxId: row.sandbox_id as string,
      state: row.state as string,
      firstSeenAt: row.first_seen_at as number,
      lastSeenAt: row.last_seen_at as number
    }));
  }

  /** When the one-off sweep `name` finished for every user, if it has. */
  migrationDone(name: string): number | undefined {
    const row = [...this.ctx.storage.sql.exec("SELECT done_at FROM migrations WHERE name = ?", name)][0];
    return row ? (row.done_at as number) : undefined;
  }

  markMigration(name: string, at: number, detail: string): void {
    this.ctx.storage.sql.exec(
      "INSERT INTO migrations (name, done_at, detail) VALUES (?, ?, ?) ON CONFLICT (name) DO NOTHING",
      name,
      at,
      detail
    );
  }
}

export const cloudIndexStub = (env: Pick<Env, "CLOUD_INDEX">) =>
  env.CLOUD_INDEX ? env.CLOUD_INDEX.get(env.CLOUD_INDEX.idFromName(CLOUD_INDEX_NAME)) : undefined;
