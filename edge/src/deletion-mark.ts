/**
 * The directory room's side of deleting an account (account-deletion.ts): the
 * mark that ends every sign-in, what the work asks of the room, and what it
 * writes down there.
 */
import { SESSION_HEADER } from "./env";
import { startAnew } from "./erase";
import { json, readJsonBody } from "./http";
import { OwnedRooms, parseOwnedRoom } from "./owned-rooms";

export const DELETION_ID_RE = /^[0-9a-f]{8}-[0-9a-f]{4}-4[0-9a-f]{3}-[89ab][0-9a-f]{3}-[0-9a-f]{12}$/;
/** Rooms erased by one step. */
const ROOMS_PER_STEP = 100;
/** Notes read, or written, at a time. */
export const NOTES_AT_ONCE = 500;
const MAX_STEP_BODY = 512 * 1024;
const NOTE_KINDS = ["workspace", "backup", "left"] as const;
export type NoteKind = (typeof NOTE_KINDS)[number];

/** What the work must still know when it has already deleted where it learned
 * it: the workspaces, where erased rooms had their backups, the machines that
 * are left. Kept here, and not only in the workflow, which forgets all of its
 * steps when it is started over. */
export interface Note {
  readonly id: string;
  readonly value: string;
}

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

  /** Empty every other table of the room, but the notes. */
  finish(now: number): void {
    this.sql.exec("UPDATE account_deletion SET finished_at = COALESCE(finished_at, ?)", now);
    const tables = [...this.sql.exec<{ name: string }>("SELECT name FROM sqlite_master WHERE type = 'table'")].map((row) => row.name);
    for (const name of tables) {
      if (name === "account_deletion" || name === "deletion_notes" || name.startsWith("sqlite_") || name.startsWith("_cf_")) continue;
      this.sql.exec(`DELETE FROM "${name.replace(/"/g, '""')}"`);
    }
  }
}

class DeletionNotes {
  constructor(private readonly sql: MarkSql) {
    sql.exec("CREATE TABLE IF NOT EXISTS deletion_notes (kind TEXT NOT NULL, id TEXT NOT NULL, value TEXT NOT NULL, PRIMARY KEY (kind, id)) WITHOUT ROWID");
  }

  add(kind: NoteKind, notes: readonly Note[]): void {
    for (const { id, value } of notes) this.sql.exec("INSERT OR REPLACE INTO deletion_notes (kind, id, value) VALUES (?, ?, ?)", kind, id, value);
  }

  /** The first ones after `after`. */
  page(kind: NoteKind, after: string): Note[] {
    return [...this.sql.exec<{ id: string; value: string }>("SELECT id, value FROM deletion_notes WHERE kind = ? AND id > ? ORDER BY id LIMIT ?", kind, after, NOTES_AT_ONCE)].map(({ id, value }) => ({ id, value }));
  }

  remove(kind: NoteKind, notes: readonly Pick<Note, "id">[]): void {
    for (const { id } of notes) this.sql.exec("DELETE FROM deletion_notes WHERE kind = ? AND id = ?", kind, id);
  }

  clear(): void {
    this.sql.exec("DELETE FROM deletion_notes");
  }
}

/** What a deletion needs of the directory room. */
export interface DirectoryRoom {
  readonly ctx: DurableObjectState;
  orgs(): string[];
  /** End every sign-in, on the sockets it holds open too. */
  endSignIns(): Promise<void>;
}

/** A directory room's side; undefined for a request it still answers itself.
 * Internal: the Worker forwards none of the `/deletion/` paths. */
export const deletionRoomRoute = async (sub: string, request: Request, room: DirectoryRoom): Promise<Response | undefined> => {
  const mark = new DeletionMark(room.ctx.storage.sql);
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
  const body = ((await readJsonBody(request, MAX_STEP_BODY)) ?? {}) as { id?: unknown; rooms?: unknown; kind?: unknown; notes?: unknown; after?: unknown };
  if (what === "orgs") return json({ orgs: room.orgs() });
  if (what === "start") {
    if (typeof body.id !== "string" || !DELETION_ID_RE.test(body.id)) return json({ error: "bad_request" }, 400);
    const id = mark.set(body.id, Date.now());
    await room.endSignIns();
    return json({ id });
  }
  // The rest is the workflow's, of an account that is marked.
  if (!mark.get()) return json({ error: "conflict" }, 409);
  const { storage } = room.ctx;
  const list = new OwnedRooms(storage.sql);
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
    const finish = () =>
      storage.transactionSync(() => {
        if (list.page(1).length > 0) return false;
        mark.finish(Date.now());
        return true;
      });
    const finished = finish();
    if (finished) startAnew(room.ctx, "this account was deleted", async () => finish());
    return json({ finished });
  }
  return notesStep(what, body, new DeletionNotes(storage.sql));
};

const notesStep = (what: string, body: { kind?: unknown; notes?: unknown; after?: unknown }, notes: DeletionNotes): Response => {
  if (what === "forget-notes") {
    notes.clear();
    return json({ ok: true });
  }
  const kind = body.kind as NoteKind;
  if (!NOTE_KINDS.includes(kind)) return json({ error: "bad_request" }, 400);
  if (what === "notes") return json({ notes: notes.page(kind, typeof body.after === "string" ? body.after : "") });
  const given = (Array.isArray(body.notes) ? body.notes : []) as Note[];
  if (!given.every((note) => typeof note?.id === "string" && typeof note.value === "string")) return json({ error: "bad_request" }, 400);
  if (what === "note") notes.add(kind, given);
  else if (what === "drop-notes") notes.remove(kind, given);
  else return json({ error: "not_found" }, 404);
  return json({ ok: true });
};
