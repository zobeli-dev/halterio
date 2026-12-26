/**
 * What the CloudAccount remembers of the machines it ran (SQLite, one
 * database per account):
 *
 *   sandboxes — every machine the person ever had here
 *   ledger    — append-only lifecycle events (create, ready, wake, sleep,
 *               stop, delete, ttl_extend, error), for disputes and debugging
 *
 * Every machine is `{provider, sandboxId}`: a person may hold machines at
 * several cloud providers. Nothing here knows what they cost: the provider
 * bills the person.
 */

export interface SandboxRef {
  readonly provider: string;
  readonly sandboxId: string;
}

export interface SandboxRecord extends SandboxRef {
  /** The session (chat), computer or sandbox it ran. */
  readonly chatId?: string;
  readonly type: string;
  readonly createdAt: number;
  readonly deletedAt?: number;
}

export type LedgerEvent =
  | "create"
  | "ready"
  | "wake"
  | "sleep"
  | "stop"
  | "delete"
  | "ttl_extend"
  /** A Cloud computer's install moved it to a release, or deferred that. */
  | "update"
  | "error";

export interface LedgerEntry {
  readonly at: number;
  readonly event: LedgerEvent;
  readonly chatId?: string;
  readonly provider?: string;
  readonly sandboxId?: string;
  readonly type?: string;
  readonly workflowId?: string;
  readonly detail?: string;
}

export const ensureLedgerTables = (sql: SqlStorage): void => {
  sql.exec(`CREATE TABLE IF NOT EXISTS sandboxes (
    provider TEXT NOT NULL, sandbox_id TEXT NOT NULL, chat_id TEXT, type TEXT NOT NULL,
    created_at INTEGER NOT NULL, deleted_at INTEGER, final_at INTEGER,
    PRIMARY KEY (provider, sandbox_id))`);
  sql.exec(`CREATE TABLE IF NOT EXISTS ledger (
    seq INTEGER PRIMARY KEY AUTOINCREMENT, at INTEGER NOT NULL, event TEXT NOT NULL,
    chat_id TEXT, provider TEXT, sandbox_id TEXT, type TEXT, workflow_id TEXT, detail TEXT)`);
};

export const recordSandbox = (sql: SqlStorage, sandbox: SandboxRecord): void => {
  sql.exec(
    "INSERT OR IGNORE INTO sandboxes (provider, sandbox_id, chat_id, type, created_at) VALUES (?, ?, ?, ?, ?)",
    sandbox.provider,
    sandbox.sandboxId,
    sandbox.chatId ?? null,
    sandbox.type,
    sandbox.createdAt
  );
};

export const markSandboxDeleted = (sql: SqlStorage, ref: SandboxRef, deletedAt: number): void => {
  sql.exec(
    "UPDATE sandboxes SET deleted_at = ? WHERE provider = ? AND sandbox_id = ? AND deleted_at IS NULL",
    deletedAt,
    ref.provider,
    ref.sandboxId
  );
};

/** The machines not known to be deleted. */
export const liveSandboxes = (sql: SqlStorage): SandboxRef[] =>
  [...sql.exec("SELECT provider, sandbox_id FROM sandboxes WHERE deleted_at IS NULL")].map((row) => ({
    provider: row.provider as string,
    sandboxId: row.sandbox_id as string
  }));

export const listSandboxes = (sql: SqlStorage): SandboxRecord[] =>
  [...sql.exec("SELECT * FROM sandboxes ORDER BY created_at")].map((row) => ({
    provider: row.provider as string,
    sandboxId: row.sandbox_id as string,
    ...(row.chat_id === null ? {} : { chatId: row.chat_id as string }),
    type: row.type as string,
    createdAt: row.created_at as number,
    ...(row.deleted_at === null ? {} : { deletedAt: row.deleted_at as number })
  }));

export const appendLedger = (sql: SqlStorage, entry: LedgerEntry): void => {
  sql.exec(
    "INSERT INTO ledger (at, event, chat_id, provider, sandbox_id, type, workflow_id, detail) VALUES (?, ?, ?, ?, ?, ?, ?, ?)",
    entry.at,
    entry.event,
    entry.chatId ?? null,
    entry.provider ?? null,
    entry.sandboxId ?? null,
    entry.type ?? null,
    entry.workflowId ?? null,
    entry.detail ?? null
  );
};

export const listLedger = (sql: SqlStorage, limit = 500): LedgerEntry[] =>
  [...sql.exec("SELECT * FROM ledger ORDER BY seq DESC LIMIT ?", limit)].reverse().map((row) => ({
    at: row.at as number,
    event: row.event as LedgerEvent,
    ...(row.chat_id === null ? {} : { chatId: row.chat_id as string }),
    ...(row.provider === null ? {} : { provider: row.provider as string }),
    ...(row.sandbox_id === null ? {} : { sandboxId: row.sandbox_id as string }),
    ...(row.type === null ? {} : { type: row.type as string }),
    ...(row.workflow_id === null ? {} : { workflowId: row.workflow_id as string }),
    ...(row.detail === null ? {} : { detail: row.detail as string })
  }));
