/**
 * Which rooms hold a person's data (docs/design/account-deletion.md).
 *
 * The apps make the ids of chats and devices, so nothing here could name the
 * rooms of one person. Each room that knows its owner therefore adds itself
 * to a list in that person's directory room (`acct1/{userId}`), once, by its
 * object id: deleting an account goes through the list.
 *
 * Rooms from before this list add themselves when they are next used.
 * scripts/owned-rooms.mjs finds the rest, and any whose adding failed,
 * through [`maintenanceRoute`].
 */
import { AUTH_USER_HEADER, type Env } from "./env";
import { eraseObject } from "./erase";
import { json, readJsonBody } from "./http";

/** `registry` and `preview` rooms are named by workspace and person, but
 * nothing remembers the workspaces a person has left. */
export const ROOM_KINDS = ["chat", "session", "device", "registry", "preview"] as const;
export type RoomKind = (typeof ROOM_KINDS)[number];
const OBJECT_ID_RE = /^[0-9a-f]{64}$/;
/** After a failure, how long a room waits before it tries again. */
const RETRY_MS = 60_000;
/** Whose room this is, and whether their list has it. Kept outside `meta`,
 * which an operator's reset empties. */
const LISTING_KEY = "listing";
interface Listing {
  readonly owner: string;
  readonly listed: boolean;
}
const LIST_PATH = "/account-devices/rooms";
const OWNER_PATH = "/owner";
const BACKUPS_PATH = "/backups";
const ERASE_PATH = "/erase";

/** The subset of `SqlStorage` the list uses. */
export interface OwnedSql {
  exec<T extends Record<string, SqlStorageValue>>(query: string, ...bindings: unknown[]): Iterable<T>;
}

export interface OwnedRoom {
  readonly kind: RoomKind;
  readonly id: string;
}

/** Where a room keeps its backup: under its owner's id. Once it is erased,
 * somebody else may have a room of the same id, before the backups of the
 * deleted account go. `before`: where it was until 27 December 2026. */
export const ownedBackup = (dir: string, owner: string, file: string): { readonly now: string; readonly before: string } => ({
  now: `${dir}/${owner}/${file}`,
  before: `${dir}/${file}`
});

/** One person's list, in their directory room. */
export class OwnedRooms {
  constructor(private readonly sql: OwnedSql) {
    sql.exec("CREATE TABLE IF NOT EXISTS owned_rooms (kind TEXT NOT NULL, id TEXT NOT NULL, PRIMARY KEY (kind, id)) WITHOUT ROWID");
  }

  add(room: OwnedRoom): void {
    this.sql.exec("INSERT OR IGNORE INTO owned_rooms (kind, id) VALUES (?, ?)", room.kind, room.id);
  }

  /** The first `limit` rooms on it. */
  page(limit: number): OwnedRoom[] {
    return [...this.sql.exec<{ kind: RoomKind; id: string }>("SELECT kind, id FROM owned_rooms ORDER BY kind, id LIMIT ?", limit)].map(({ kind, id }) => ({ kind, id }));
  }

  remove(room: OwnedRoom): void {
    this.sql.exec("DELETE FROM owned_rooms WHERE kind = ? AND id = ?", room.kind, room.id);
  }
}

export const parseOwnedRoom = (body: unknown): OwnedRoom | undefined => {
  const { kind, id } = (body ?? {}) as { kind?: unknown; id?: unknown };
  if (!ROOM_KINDS.includes(kind as RoomKind) || typeof id !== "string" || !OBJECT_ID_RE.test(id)) return undefined;
  return { kind: kind as RoomKind, id };
};

/** What a room says about itself: it knows no owner, its owner's list names
 * it, or doesn't yet. Never who the owner is. */
export type Ownership = "none" | "listed" | "unlisted";

/** A room's side: it adds itself to its owner's list, and empties itself when
 * their account is deleted. */
export class RoomListing {
  /** Whose list is known to have it. */
  private listedFor: string | undefined;
  private flight: { readonly owner: string; readonly work: Promise<boolean> } | undefined;
  private notBefore = 0;
  /** The last one it was added for has no account any more. */
  private accountGone = false;
  private erased = false;

  /** `backups`: the room's objects in R2, when it is `owner`'s. */
  constructor(
    private readonly ctx: DurableObjectState,
    private readonly env: Pick<Env, "REGISTRY_ROOMS">,
    private readonly kind: RoomKind,
    private readonly backups: (owner: string) => readonly string[] = () => []
  ) {}

  /** `owner` has this room. The first time, it goes on their list, in the
   * background; if that fails, a later request tries again. */
  note(owner: string, now = Date.now()): void {
    if (this.listedFor === owner || this.flight || now < this.notBefore) return;
    this.ctx.waitUntil(this.list(owner, false));
  }

  /** `owner` comes to a room that is theirs or, `fresh`, nobody's yet. That
   * one is theirs only once their list has it: so none goes unlisted, and
   * nothing begins for an account that was deleted. The refusal, if any. */
  async claim(owner: string, fresh: boolean): Promise<Response | undefined> {
    if (!fresh) this.note(owner);
    if (!fresh || this.listedFor === owner || (await this.list(owner, true))) return undefined;
    // Once more at once: the directory room may just have moved or restarted.
    if (!this.accountGone && (await this.list(owner, true))) return undefined;
    return this.accountGone
      ? json({ error: "signed_out", message: "This account has been deleted." }, 401)
      : json({ error: "unavailable", message: "Halterio couldn’t open this just now. Try again." }, 503);
  }

  /** `POST /owner` ([`maintenanceRoute`] only), `POST /backups` and `POST
   * /erase` ([`backupsOf`] and [`eraseRoom`] only): a request from outside
   * always carries its caller, and those get no answer here. An erased room
   * answers nothing else. */
  async route(request: Request, url: URL, knownOwner: () => string | undefined = () => undefined): Promise<Response | undefined> {
    const inside = !request.headers.has(AUTH_USER_HEADER);
    if (inside && (url.pathname === ERASE_PATH || url.pathname === BACKUPS_PATH)) {
      const { owner } = ((await readJsonBody(request, 1024)) ?? {}) as { owner?: unknown };
      if (typeof owner !== "string" || owner === "") return json({ error: "bad_request" }, 400);
      const has = this.erased ? undefined : (knownOwner() ?? (await this.kept())?.owner);
      // One somebody else has since is left alone.
      const theirs = has === undefined || has === owner;
      if (url.pathname === BACKUPS_PATH) return json({ backups: theirs && !this.erased ? this.backups(owner) : [] });
      if (theirs) await this.erase();
      return json({ erased: theirs });
    }
    if (this.erased) return json({ error: "gone" }, 410);
    if (!inside || url.pathname !== OWNER_PATH) return undefined;
    const kept = await this.kept();
    const owner = knownOwner() ?? kept?.owner;
    let ownership: Ownership = "none";
    if (owner) {
      const listed = (kept?.listed && kept.owner === owner) || (url.searchParams.get("write") === "1" && (await this.list(owner, false)));
      ownership = listed ? "listed" : "unlisted";
    }
    return json({ ownership });
  }

  /** Empty this room for good. Its backups are the caller's to delete. */
  private async erase(): Promise<void> {
    this.erased = true;
    for (const ws of this.ctx.getWebSockets()) {
      try {
        ws.close(4401, "signed out");
      } catch {
        /* already gone */
      }
    }
    await eraseObject(this.ctx, "this room was erased");
  }

  private kept(): Promise<Listing | undefined> {
    return this.ctx.storage.get<Listing>(LISTING_KEY);
  }

  private async list(owner: string, fresh: boolean): Promise<boolean> {
    // One at a time; another person's comes after.
    while (this.flight && this.flight.owner !== owner) await this.flight.work;
    this.flight ??= {
      owner,
      work: this.add(owner, fresh)
        .catch((e: unknown) => {
          console.warn("owner's room list", String(e));
          this.notBefore = Date.now() + RETRY_MS;
          return false;
        })
        .finally(() => (this.flight = undefined))
    };
    return this.flight.work;
  }

  private async add(owner: string, fresh: boolean): Promise<boolean> {
    const kept = await this.kept();
    if (!kept?.listed || kept.owner !== owner) {
      // First that it is theirs: if the rest fails and nobody comes back, the
      // sweep still finds it. One that is still empty has nothing to find.
      if (!fresh) await this.ctx.storage.put(LISTING_KEY, { owner, listed: false } satisfies Listing);
      const ns = this.env.REGISTRY_ROOMS;
      this.accountGone = false;
      const res = await ns.get(ns.idFromName(`acct1/${owner}`)).fetch(`https://registry${LIST_PATH}${fresh ? "?fresh=1" : ""}`, {
        method: "POST",
        headers: { [AUTH_USER_HEADER]: owner, "content-type": "application/json" },
        body: JSON.stringify({ kind: this.kind, id: this.ctx.id.toString() })
      });
      this.accountGone = res.status === 410;
      if (!res.ok) throw new Error(`HTTP ${res.status}`);
      if (this.erased) return false;
      await this.ctx.storage.put(LISTING_KEY, { owner, listed: true } satisfies Listing);
    }
    this.listedFor = owner;
    return true;
  }
}

type Rooms = Pick<Env, "CHAT_ROOMS" | "SESSION_ROOMS" | "DEVICE_ROOMS" | "REGISTRY_ROOMS" | "PREVIEW_ROOMS">;
const namespaceOf = (env: Rooms, kind: RoomKind): DurableObjectNamespace =>
  ({ chat: env.CHAT_ROOMS, session: env.SESSION_ROOMS, device: env.DEVICE_ROOMS, registry: env.REGISTRY_ROOMS, preview: env.PREVIEW_ROOMS })[kind];

const askRoom = async <T>(env: Rooms, room: OwnedRoom, path: string, owner: string): Promise<T> => {
  const ns = namespaceOf(env, room.kind);
  const res = await ns.get(ns.idFromString(room.id)).fetch(`https://room${path}`, {
    method: "POST",
    headers: { "content-type": "application/json" },
    body: JSON.stringify({ owner })
  });
  if (!res.ok) throw new Error(`${path} of a ${room.kind} room: HTTP ${res.status}`);
  return (await res.json()) as T;
};

/** `room`'s objects in R2, if `owner` has it. Asked before it is erased: some
 * are named by what the room holds. */
export const backupsOf = async (env: Rooms, room: OwnedRoom, owner: string): Promise<string[]> =>
  (await askRoom<{ backups: string[] }>(env, room, BACKUPS_PATH, owner)).backups;

/** Empty `room` for good, if `owner` has it (deletion-workflow.ts). */
export const eraseRoom = async (env: Rooms, room: OwnedRoom, owner: string): Promise<void> => {
  await askRoom(env, room, ERASE_PATH, owner);
};

/** Rooms one sweep request may name. */
const MAX_SWEEP = 100;
const MIN_KEY_LENGTH = 32;

const sameText = async (a: string, b: string): Promise<boolean> => {
  const digest = async (text: string) => new Uint8Array(await crypto.subtle.digest("SHA-256", new TextEncoder().encode(text)));
  const [x, y] = await Promise.all([digest(a), digest(b)]);
  return x.reduce((diff, byte, i) => diff | (byte ^ y[i]!), 0) === 0;
};

/**
 * `POST /maintenance/rooms {kind, ids, write?}` for scripts/owned-rooms.mjs:
 * whether each room is on its owner's list, and with `write`, putting it
 * there. Off (404) unless the secret `MAINTENANCE_KEY` is set. It answers no
 * person's id.
 */
export const maintenanceRoute = async (request: Request, env: Env, url: URL): Promise<Response | undefined> => {
  if (url.pathname !== "/maintenance/rooms") return undefined;
  const key = env.MAINTENANCE_KEY ?? "";
  if (key.length < MIN_KEY_LENGTH) return json({ error: "not_found" }, 404);
  if (!(await sameText(request.headers.get("authorization") ?? "", `Bearer ${key}`))) return json({ error: "unauthenticated" }, 401);
  if (request.method !== "POST") return json({ error: "method_not_allowed" }, 405);
  const body = (await readJsonBody(request, 16_384)) as { kind?: unknown; ids?: unknown; write?: unknown } | undefined;
  const kind = body?.kind as RoomKind;
  const ids = body?.ids;
  if (!ROOM_KINDS.includes(kind) || !Array.isArray(ids) || ids.length === 0 || ids.length > MAX_SWEEP) return json({ error: "bad_request" }, 400);
  const ns = namespaceOf(env, kind);
  const rooms = await Promise.all(
    (ids as unknown[]).map(async (id): Promise<{ id: unknown; ownership: Ownership | "failed" }> => {
      try {
        if (typeof id !== "string" || !OBJECT_ID_RE.test(id)) return { id, ownership: "failed" };
        const res = await ns.get(ns.idFromString(id)).fetch(`https://room${OWNER_PATH}${body?.write === true ? "?write=1" : ""}`, { method: "POST" });
        if (!res.ok) return { id, ownership: "failed" };
        return { id, ownership: ((await res.json()) as { ownership: Ownership }).ownership };
      } catch (e) {
        console.warn("room sweep", kind, String(id), String(e));
        return { id, ownership: "failed" };
      }
    })
  );
  return json({ rooms });
};
