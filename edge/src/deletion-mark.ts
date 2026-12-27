/**
 * The directory room's side of deleting an account (account-deletion.ts): the
 * mark that ends every sign-in, and what the work asks of the room.
 */
import { SESSION_HEADER } from "./env";
import { json, readJsonBody } from "./http";
import { OwnedRooms, parseOwnedRoom } from "./owned-rooms";

export const DELETION_ID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
/** Rooms erased by one step. */
const ROOMS_PER_STEP = 100;

/** The subset of `SqlStorage` the mark uses. */
interface MarkSql {
  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): Iterable<T>;
}

/** The mark in a directory room: this account is deleted (`finished`), or on
 * its way. */
export class DeletionMark {
  constructor(private readonly sql: MarkSql) {
    sql.exec("CREATE TABLE IF NOT EXISTS account_deletion (id TEXT PRIMARY KEY, started_at INTEGER NOT NULL, finished_at INTEGER)");
  }

  get(): { id: string; finished: boolean } | undefined {
    const row = [...this.sql.exec<{ id: string; finished_at: number | null }>("SELECT id, finished_at FROM account_deletion LIMIT 1")][0];
    return row && { id: row.id, finished: row.finished_at !== null };
  }

  /** The mark's id: `id`, or the one it already has. */
  set(id: string, now: number): string {
    const known = this.get()?.id;
    if (known !== undefined) return known;
    this.sql.exec("INSERT INTO account_deletion (id, started_at) VALUES (?, ?)", id, now);
    return id;
  }

  /** Empty every other table of the room. */
  finish(now: number): void {
    this.sql.exec("UPDATE account_deletion SET finished_at = COALESCE(finished_at, ?)", now);
    const tables = [...this.sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table'")].map((row) => row.name);
    for (const name of tables) {
      if (name === "account_deletion" || name.startsWith("sqlite_") || name.startsWith("_cf_")) continue;
      this.sql.exec(`DELETE FROM "${name.replace(/"/g, '""')}"`);
    }
  }
}

/** What a deletion needs of the directory room. */
export interface DirectoryRoom {
  readonly storage: DurableObjectStorage;
  orgs(): string[];
  /** End every sign-in, on the sockets it holds open too. */
  endSignIns(): Promise<void>;
}

/** A directory room's side; undefined for a request it still answers itself.
 * Internal: the Worker forwards none of the `/deletion/` paths. */
export const deletionRoomRoute = async (sub: string, request: Request, room: DirectoryRoom): Promise<Response | undefined> => {
  const mark = new DeletionMark(room.storage.sql);
  if (sub.startsWith("/deletion/")) return deletionStep(sub.slice("/deletion/".length), request, room, mark);
  const deletion = mark.get();
  if (!deletion) return undefined;
  if (sub === "/session") return json({ ended: true });
  // A room from before the list still goes on it, to be erased; no new one.
  if (sub === "/rooms" && !deletion.finished && new URL(request.url).searchParams.get("fresh") !== "1") return undefined;
  // As any sign-in that ended: the apps know that answer, and sign out.
  if (request.headers.has(SESSION_HEADER)) return json({ error: "signed_out", message: "This account has been deleted." }, 401);
  return json({ error: "account_deleted", message: "This account has been deleted." }, 410);
};

const deletionStep = async (what: string, request: Request, room: DirectoryRoom, mark: DeletionMark): Promise<Response> => {
  if (request.method !== "POST") return json({ error: "not_found" }, 404);
  const body = ((await readJsonBody(request, 64 * 1024)) ?? {}) as { id?: unknown; rooms?: unknown };
  if (what === "orgs") return json({ orgs: room.orgs() });
  if (what === "start") {
    if (typeof body.id !== "string" || !DELETION_ID_RE.test(body.id)) return json({ error: "bad_request" }, 400);
    const id = mark.set(body.id, Date.now());
    await room.endSignIns();
    return json({ id });
  }
  // The rest is the workflow's, of an account that is marked.
  if (!mark.get()) return json({ error: "conflict" }, 409);
  const list = new OwnedRooms(room.storage.sql);
  if (what === "rooms") return json({ rooms: list.page(ROOMS_PER_STEP) });
  if (what === "erased") {
    for (const one of Array.isArray(body.rooms) ? body.rooms : []) {
      const gone = parseOwnedRoom(one);
      if (gone) list.remove(gone);
    }
    return json({ ok: true });
  }
  if (what === "finish") {
    // With the list empty: one that came last is erased first.
    const finished = room.storage.transactionSync(() => {
      if (list.page(1).length > 0) return false;
      mark.finish(Date.now());
      return true;
    });
    return json({ finished });
  }
  return json({ error: "not_found" }, 404);
};
