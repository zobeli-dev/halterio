/**
 * BotIndex — ONE Durable Object (`bot1`) for what the Halterio bot looks up
 * before it knows whose account a request is for (docs/design/halterio-bot.md
 * §11.5):
 *
 * - Linear workspaces that installed the app, each with its app token
 *   **sealed by the vault** (`sealSystem`, purpose `bot:linear:<org id>`):
 *   this object's storage never holds a token in the clear. Linear's access
 *   tokens last a day; this object refreshes them, one refresh at a time.
 * - identity links: (Linear workspace, Linear user) → account, and GitHub
 *   user id → account;
 * - task id → account, for the events and ack routes;
 * - webhook deliveries already taken (`Linear-Delivery`, `X-GitHub-Delivery`);
 * - one-time OAuth states for the Linear install and link.
 *
 * Writes are a handful per task and per link, so one instance is no hotspot.
 */
import { DurableObject } from "cloudflare:workers";
import type { Env } from "../env";
import { TASK_RETENTION_MS } from "./bot";
import { LINEAR_API, refreshTokens, type FetchFn, type LinearTokenSet } from "./linear";

export const BOT_INDEX_NAME = "bot1";

export const botIndexStub = (env: Pick<Env, "BOT_INDEX">): DurableObjectStub<BotIndex> | undefined =>
  env.BOT_INDEX ? env.BOT_INDEX.get(env.BOT_INDEX.idFromName(BOT_INDEX_NAME)) : undefined;

export interface BotOwner {
  readonly orgId: string;
  readonly userId: string;
}

export type OAuthStep = "app" | "link";

export interface LinearLinkView {
  readonly organizationId: string;
  readonly organizationName?: string;
  readonly userId: string;
  readonly userName?: string;
  /** The app is installed in that workspace. */
  readonly installed: boolean;
  readonly linkedAt: number;
}

export interface GithubLinkView {
  readonly id: number;
  readonly login: string;
  readonly linkedAt: number;
}

/** How long an OAuth state is good for. */
const STATE_TTL_MS = 10 * 60_000;
/** How long a delivery id is remembered (Linear retries for 6 hours,
 * GitHub's Redeliver keeps the id). */
const DELIVERY_TTL_MS = 3 * 86_400_000;
/** Refresh an access token this long before it runs out. */
const REFRESH_AHEAD_MS = 10 * 60_000;
const LINEAR_ID_RE = /^[A-Za-z0-9-]{1,64}$/;

const purpose = (organizationId: string): string => `bot:linear:${organizationId}`;

export class BotIndex extends DurableObject<Env> {
  private readonly sql: SqlStorage;
  /** One refresh in flight per workspace. */
  private readonly refreshing = new Map<string, Promise<string | undefined>>();
  private readonly fetchFn: FetchFn = (input, init) => fetch(input, init);

  constructor(ctx: DurableObjectState, env: Env) {
    super(ctx, env);
    const sql = (this.sql = ctx.storage.sql);
    sql.exec(`CREATE TABLE IF NOT EXISTS linear_installs (
      organization_id TEXT PRIMARY KEY, name TEXT, url_key TEXT, app_user_id TEXT,
      envelope TEXT NOT NULL, expires_at INTEGER, by_org TEXT NOT NULL, by_user TEXT NOT NULL,
      updated_at INTEGER NOT NULL)`);
    sql.exec(`CREATE TABLE IF NOT EXISTS linear_links (
      organization_id TEXT NOT NULL, linear_user_id TEXT NOT NULL, linear_name TEXT, organization_name TEXT,
      org_id TEXT NOT NULL, user_id TEXT NOT NULL, created_at INTEGER NOT NULL,
      PRIMARY KEY (organization_id, linear_user_id))`);
    sql.exec("CREATE INDEX IF NOT EXISTS linear_links_owner ON linear_links (org_id, user_id)");
    sql.exec(`CREATE TABLE IF NOT EXISTS github_links (
      github_user_id INTEGER PRIMARY KEY, login TEXT NOT NULL, org_id TEXT NOT NULL, user_id TEXT NOT NULL,
      created_at INTEGER NOT NULL)`);
    sql.exec("CREATE INDEX IF NOT EXISTS github_links_owner ON github_links (org_id, user_id)");
    sql.exec(`CREATE TABLE IF NOT EXISTS tasks (
      task_id TEXT PRIMARY KEY, org_id TEXT NOT NULL, user_id TEXT NOT NULL, created_at INTEGER NOT NULL)`);
    sql.exec(`CREATE TABLE IF NOT EXISTS deliveries (
      source TEXT NOT NULL, delivery_id TEXT NOT NULL, at INTEGER NOT NULL, PRIMARY KEY (source, delivery_id))`);
    sql.exec(`CREATE TABLE IF NOT EXISTS oauth_states (
      state TEXT PRIMARY KEY, org_id TEXT NOT NULL, user_id TEXT NOT NULL, step TEXT NOT NULL, created_at INTEGER NOT NULL)`);
  }

  private prune(now: number): void {
    this.sql.exec("DELETE FROM deliveries WHERE at < ?", now - DELIVERY_TTL_MS);
    this.sql.exec("DELETE FROM oauth_states WHERE created_at < ?", now - STATE_TTL_MS);
    this.sql.exec("DELETE FROM tasks WHERE created_at < ?", now - TASK_RETENTION_MS - 86_400_000);
  }

  /** Forget an account that is deleted: its links, tasks and unfinished
   * sign-ins, and the app of each Linear workspace it was the last here to
   * use. An app others still use stays, without who installed it. */
  forgetPerson(userId: string): void {
    const sql = this.sql;
    const used = [
      ...sql.exec("SELECT organization_id FROM linear_links WHERE user_id = ? UNION SELECT organization_id FROM linear_installs WHERE by_user = ?", userId, userId)
    ].map((row) => row.organization_id as string);
    for (const table of ["linear_links", "github_links", "tasks", "oauth_states"]) sql.exec(`DELETE FROM ${table} WHERE user_id = ?`, userId);
    for (const id of used) {
      sql.exec("DELETE FROM linear_installs WHERE organization_id = ? AND NOT EXISTS (SELECT 1 FROM linear_links WHERE organization_id = ?)", id, id);
    }
    sql.exec("UPDATE linear_installs SET by_org = '', by_user = '' WHERE by_user = ?", userId);
  }

  // ── deliveries ──────────────────────────────────────────────────────────

  /** True the first time `(source, id)` is seen; false for a repeat. */
  claimDelivery(source: string, id: string): boolean {
    const now = Date.now();
    this.prune(now);
    const seen = [...this.sql.exec("SELECT 1 FROM deliveries WHERE source = ? AND delivery_id = ?", source, id)].length > 0;
    if (seen) return false;
    this.sql.exec("INSERT INTO deliveries (source, delivery_id, at) VALUES (?, ?, ?)", source, id, now);
    return true;
  }

  /** Give a delivery back (its work failed before anything was posted), so
   * the sender's retry is taken. */
  releaseDelivery(source: string, id: string): void {
    this.sql.exec("DELETE FROM deliveries WHERE source = ? AND delivery_id = ?", source, id);
  }

  // ── OAuth states ────────────────────────────────────────────────────────

  newState(owner: BotOwner, step: OAuthStep): string {
    const now = Date.now();
    this.prune(now);
    const state = crypto.randomUUID().replace(/-/g, "") + crypto.randomUUID().replace(/-/g, "");
    this.sql.exec("INSERT INTO oauth_states (state, org_id, user_id, step, created_at) VALUES (?, ?, ?, ?, ?)", state, owner.orgId, owner.userId, step, now);
    return state;
  }

  /** The state's owner and step, once (it's used up). */
  takeState(state: string): (BotOwner & { step: OAuthStep }) | undefined {
    if (!/^[0-9a-f]{64}$/.test(state)) return undefined;
    this.prune(Date.now());
    const row = [...this.sql.exec("SELECT org_id, user_id, step FROM oauth_states WHERE state = ?", state)][0];
    this.sql.exec("DELETE FROM oauth_states WHERE state = ?", state);
    return row ? { orgId: row.org_id as string, userId: row.user_id as string, step: row.step as OAuthStep } : undefined;
  }

  // ── Linear installs ─────────────────────────────────────────────────────

  private vault() {
    const vault = this.env.VAULT;
    if (!vault) throw new Error("the vault isn't bound");
    return vault;
  }

  private async seal(organizationId: string, tokens: LinearTokenSet): Promise<string> {
    const sealed = await this.vault().sealSystem(purpose(organizationId), JSON.stringify(tokens));
    if (!sealed.ok) throw new Error(`vault seal: ${sealed.error}`);
    return sealed.value;
  }

  /** The workspace's app token, sealed; replaces an earlier install's. */
  async saveLinearInstall(
    organization: { id: string; name?: string; urlKey?: string },
    appUserId: string | undefined,
    tokens: LinearTokenSet,
    by: BotOwner
  ): Promise<void> {
    if (!LINEAR_ID_RE.test(organization.id)) throw new Error("bad organization id");
    const envelope = await this.seal(organization.id, tokens);
    this.sql.exec(
      `INSERT INTO linear_installs (organization_id, name, url_key, app_user_id, envelope, expires_at, by_org, by_user, updated_at)
       VALUES (?, ?, ?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (organization_id) DO UPDATE SET name = excluded.name, url_key = excluded.url_key,
         app_user_id = excluded.app_user_id, envelope = excluded.envelope, expires_at = excluded.expires_at,
         by_org = excluded.by_org, by_user = excluded.by_user, updated_at = excluded.updated_at`,
      organization.id,
      organization.name ?? null,
      organization.urlKey ?? null,
      appUserId ?? null,
      envelope,
      tokens.expiresAt ?? null,
      by.orgId,
      by.userId,
      Date.now()
    );
  }

  /** Forget a workspace's install (Linear refused its token for good). */
  removeLinearInstall(organizationId: string): void {
    this.sql.exec("DELETE FROM linear_installs WHERE organization_id = ?", organizationId);
  }

  linearInstalled(organizationId: string): boolean {
    return [...this.sql.exec("SELECT 1 FROM linear_installs WHERE organization_id = ?", organizationId)].length > 0;
  }

  /** The workspace's app access token, refreshed first when it's about to
   * run out; undefined when the app isn't installed there (or its token
   * can't be renewed). */
  async linearToken(organizationId: string): Promise<string | undefined> {
    const pending = this.refreshing.get(organizationId);
    if (pending) return pending;
    const work = this.openOrRefresh(organizationId).finally(() => this.refreshing.delete(organizationId));
    this.refreshing.set(organizationId, work);
    return work;
  }

  private async openOrRefresh(organizationId: string): Promise<string | undefined> {
    const row = [...this.sql.exec("SELECT envelope, expires_at FROM linear_installs WHERE organization_id = ?", organizationId)][0];
    if (!row) return undefined;
    const opened = await this.vault().openSystem(purpose(organizationId), row.envelope as string);
    if (!opened.ok) {
      console.error("bot: a Linear install doesn't open", organizationId, opened.error);
      return undefined;
    }
    if (opened.value.resealed) {
      this.sql.exec("UPDATE linear_installs SET envelope = ? WHERE organization_id = ? AND envelope = ?", opened.value.resealed, organizationId, row.envelope);
    }
    const tokens = JSON.parse(opened.value.plaintext) as LinearTokenSet;
    const now = Date.now();
    if (tokens.expiresAt === undefined || tokens.expiresAt - now > REFRESH_AHEAD_MS) return tokens.accessToken;
    const clientId = this.env.LINEAR_BOT_CLIENT_ID;
    const clientSecret = this.env.LINEAR_BOT_CLIENT_SECRET;
    if (!tokens.refreshToken || !clientId || !clientSecret) return tokens.expiresAt > now ? tokens.accessToken : undefined;
    const outcome = await refreshTokens(
      { api: this.env.BOT_LINEAR_API_URL ?? LINEAR_API, clientId, clientSecret, refreshToken: tokens.refreshToken },
      this.fetchFn,
      now
    );
    if (outcome.kind === "ok") {
      const next: LinearTokenSet = { ...outcome.tokens, refreshToken: outcome.tokens.refreshToken ?? tokens.refreshToken };
      const envelope = await this.seal(organizationId, next);
      this.sql.exec("UPDATE linear_installs SET envelope = ?, expires_at = ?, updated_at = ? WHERE organization_id = ?", envelope, next.expiresAt ?? null, Date.now(), organizationId);
      return next.accessToken;
    }
    console.warn("bot: Linear token refresh failed", organizationId, outcome.kind, outcome.reason);
    return tokens.expiresAt > now ? tokens.accessToken : undefined;
  }

  // ── links ───────────────────────────────────────────────────────────────

  linkLinear(link: { organizationId: string; organizationName?: string; userId: string; userName?: string }, owner: BotOwner): void {
    if (!LINEAR_ID_RE.test(link.organizationId) || !LINEAR_ID_RE.test(link.userId)) throw new Error("bad Linear id");
    this.sql.exec(
      `INSERT INTO linear_links (organization_id, linear_user_id, linear_name, organization_name, org_id, user_id, created_at)
       VALUES (?, ?, ?, ?, ?, ?, ?)
       ON CONFLICT (organization_id, linear_user_id) DO UPDATE SET linear_name = excluded.linear_name,
         organization_name = excluded.organization_name, org_id = excluded.org_id, user_id = excluded.user_id,
         created_at = excluded.created_at`,
      link.organizationId,
      link.userId,
      link.userName ?? null,
      link.organizationName ?? null,
      owner.orgId,
      owner.userId,
      Date.now()
    );
  }

  linearOwner(organizationId: string, linearUserId: string): BotOwner | undefined {
    const row = [...this.sql.exec("SELECT org_id, user_id FROM linear_links WHERE organization_id = ? AND linear_user_id = ?", organizationId, linearUserId)][0];
    return row ? { orgId: row.org_id as string, userId: row.user_id as string } : undefined;
  }

  /** One GitHub user per account and one account per GitHub user: a new
   * link replaces both. */
  linkGithub(githubUserId: number, login: string, owner: BotOwner): void {
    this.sql.exec("DELETE FROM github_links WHERE org_id = ? AND user_id = ?", owner.orgId, owner.userId);
    this.sql.exec(
      `INSERT INTO github_links (github_user_id, login, org_id, user_id, created_at) VALUES (?, ?, ?, ?, ?)
       ON CONFLICT (github_user_id) DO UPDATE SET login = excluded.login, org_id = excluded.org_id,
         user_id = excluded.user_id, created_at = excluded.created_at`,
      githubUserId,
      login,
      owner.orgId,
      owner.userId,
      Date.now()
    );
  }

  githubOwner(githubUserId: number): BotOwner | undefined {
    const row = [...this.sql.exec("SELECT org_id, user_id FROM github_links WHERE github_user_id = ?", githubUserId)][0];
    return row ? { orgId: row.org_id as string, userId: row.user_id as string } : undefined;
  }

  links(owner: BotOwner): { linear: LinearLinkView[]; github?: GithubLinkView } {
    const linear = [
      ...this.sql.exec(
        `SELECT l.organization_id, l.organization_name, l.linear_user_id, l.linear_name, l.created_at,
           i.organization_id AS installed, i.name AS install_name
         FROM linear_links l LEFT JOIN linear_installs i ON i.organization_id = l.organization_id
         WHERE l.org_id = ? AND l.user_id = ? ORDER BY l.created_at`,
        owner.orgId,
        owner.userId
      )
    ].map(
      (r): LinearLinkView => ({
        organizationId: r.organization_id as string,
        ...((r.organization_name ?? r.install_name) ? { organizationName: (r.organization_name ?? r.install_name) as string } : {}),
        userId: r.linear_user_id as string,
        ...(r.linear_name ? { userName: r.linear_name as string } : {}),
        installed: r.installed !== null,
        linkedAt: r.created_at as number
      })
    );
    const g = [...this.sql.exec("SELECT github_user_id, login, created_at FROM github_links WHERE org_id = ? AND user_id = ?", owner.orgId, owner.userId)][0];
    return { linear, ...(g ? { github: { id: g.github_user_id as number, login: g.login as string, linkedAt: g.created_at as number } } : {}) };
  }

  /** Remove an account's links to `source`; how many went. */
  unlink(source: "linear" | "github", owner: BotOwner): number {
    const table = source === "linear" ? "linear_links" : "github_links";
    const before = [...this.sql.exec(`SELECT COUNT(*) AS n FROM ${table} WHERE org_id = ? AND user_id = ?`, owner.orgId, owner.userId)][0]?.n as number;
    this.sql.exec(`DELETE FROM ${table} WHERE org_id = ? AND user_id = ?`, owner.orgId, owner.userId);
    return before;
  }

  // ── tasks ───────────────────────────────────────────────────────────────

  bindTask(taskId: string, owner: BotOwner): void {
    this.sql.exec("INSERT OR IGNORE INTO tasks (task_id, org_id, user_id, created_at) VALUES (?, ?, ?, ?)", taskId, owner.orgId, owner.userId, Date.now());
  }

  taskOwner(taskId: string): BotOwner | undefined {
    const row = [...this.sql.exec("SELECT org_id, user_id FROM tasks WHERE task_id = ?", taskId)][0];
    return row ? { orgId: row.org_id as string, userId: row.user_id as string } : undefined;
  }
}
