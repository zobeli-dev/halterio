// The browser's copy of the registry room (registry-and-bff §A1, §A8): rows keyed by
// (kind, id), the cursor, the presence map, and the ops this tab has pushed that the
// room has not acked yet, replayed on top of the rows with the room's own merge rules.
//
// Pure: no socket, no timers. `RegistrySocket` feeds it.
//
// One rule differs from the Rust replica on purpose: after a full state the table is
// REPLACED and nothing is ever pushed back to re-seed the room. A browser's rows are a
// cache, not a source of truth; engines re-seed.

import { Hlc } from "./hlc";

export type FieldValue = string | number | boolean | null | FieldValue[] | { [key: string]: FieldValue };

export interface RegistryRow {
  kind: string;
  id: string;
  /** Seq of the batch that last touched the row. */
  seq: number;
  /** Tombstone: keep it in the table, treat it as absent in every read. */
  deleted: boolean;
  delHlc?: string;
  fields: Record<string, FieldValue>;
  /** Per-field HLC. */
  clocks: Record<string, string>;
}

export interface RegistryOp {
  kind: string;
  id: string;
  op: "upsert" | "update" | "delete";
  set?: Record<string, FieldValue>;
  hlc: string;
}

export interface StateFrame {
  t: "state";
  seq: number;
  full: boolean;
  gcFloor?: number;
  rows: RegistryRow[];
  presence?: Record<string, number>;
}

export interface RowsFrame {
  t: "rows";
  seq: number;
  rows: RegistryRow[];
}

export interface PendingBatch {
  batch: string;
  ops: RegistryOp[];
  inFlight: boolean;
}

const key = (kind: string, id: string): string => `${kind}\u0000${id}`;

/** The newest clock on a row: its field clocks and its delete clock. */
export function newestClock(row: Pick<RegistryRow, "clocks" | "delHlc"> | undefined): string | undefined {
  if (!row) return undefined;
  let best = row.delHlc;
  for (const clock of Object.values(row.clocks)) if (best === undefined || clock > best) best = clock;
  return best;
}

/**
 * The room's merge (`edge/src/registry-core.ts:114-164`), for the optimistic overlay.
 * Returns the row after `op`, the same object when nothing applied.
 */
export function mergeOp(row: RegistryRow | undefined, op: RegistryOp): RegistryRow | undefined {
  if (op.op === "delete") {
    if (!row) return { kind: op.kind, id: op.id, seq: 0, deleted: true, delHlc: op.hlc, fields: {}, clocks: {} };
    if (row.deleted) return row.delHlc !== undefined && op.hlc <= row.delHlc ? row : { ...row, delHlc: op.hlc };
    const newest = newestClock(row);
    if (newest !== undefined && op.hlc <= newest) return row;
    return { kind: row.kind, id: row.id, seq: row.seq, deleted: true, delHlc: op.hlc, fields: {}, clocks: {} };
  }
  const set = op.set ?? {};
  let base = row;
  if (!base || base.deleted) {
    // `update` never creates or revives.
    if (op.op === "update") return row;
    if (base?.deleted && base.delHlc !== undefined && op.hlc <= base.delHlc) return row;
    base = { kind: op.kind, id: op.id, seq: base?.seq ?? 0, deleted: false, ...(base?.delHlc !== undefined ? { delHlc: base.delHlc } : {}), fields: {}, clocks: {} };
  }
  let fields = base.fields;
  let clocks = base.clocks;
  let changed = base !== row;
  for (const [name, value] of Object.entries(set)) {
    const stored = clocks[name];
    if (stored !== undefined && op.hlc <= stored) continue;
    if (!changed || fields === base.fields) {
      fields = { ...fields };
      clocks = { ...clocks };
      changed = true;
    }
    if (value === null) delete fields[name];
    else fields[name] = value;
    clocks[name] = op.hlc;
  }
  return changed ? { ...base, fields, clocks } : row;
}

export class RegistryReplica {
  /** Last applied seq, or null before the first state. */
  cursor: number | null = null;
  /** deviceId → freshest presence beat (epoch ms). `max` across frames and reconnects. */
  readonly presence = new Map<string, number>();
  /** Bumped on every change to rows, overlay or presence. */
  version = 0;
  gcFloor = 0;

  private rows = new Map<string, RegistryRow>();
  private pending: PendingBatch[] = [];
  private overlay: Map<string, RegistryRow | undefined> | undefined;
  private readonly hlc: Hlc;

  constructor(
    /** The HLC writer suffix: `web-{8 hex}-{4 hex per tab}`. */
    readonly writer: string,
  ) {
    this.hlc = new Hlc(writer);
  }

  // ── frames ──

  /** The hello reply. A full state replaces the table; an incremental one upserts. */
  applyState(frame: StateFrame, now: number): void {
    if (frame.full) this.rows = new Map();
    for (const row of frame.rows ?? []) this.put(row);
    this.cursor = frame.seq;
    this.gcFloor = frame.gcFloor ?? 0;
    // A fresh state with an empty map must not erase freshness already seen.
    for (const [device, at] of Object.entries(frame.presence ?? {})) this.notePresence(device, at, now, false);
    this.touch();
  }

  /**
   * A broadcast. Rows always apply. `gap: true` = a batch was missed: the cursor is left
   * alone and the caller reconnects, which backfills from the old cursor.
   */
  applyRows(frame: RowsFrame): { gap: boolean } {
    for (const row of frame.rows ?? []) this.put(row);
    this.touch();
    const cursor = this.cursor ?? 0;
    if (frame.seq > cursor + 1) return { gap: true };
    if (frame.seq > cursor) this.cursor = frame.seq;
    return { gap: false };
  }

  /**
   * A presence beat. A live frame counts at the local receive time, as the desktop does
   * (sync/src/registry.rs): the sender's clock may be behind (it would read offline) or
   * ahead (it would read online long after it left). A snapshot's `at` is the sender's
   * clock, capped at now.
   */
  notePresence(device: string, at: number, now: number, live = true): void {
    if (typeof device !== "string" || device === "" || typeof at !== "number" || !Number.isFinite(at)) return;
    const value = live ? now : Math.min(at, now);
    const have = this.presence.get(device);
    if (have === undefined || value > have) {
      this.presence.set(device, value);
      this.version++;
    }
  }

  private put(row: RegistryRow): void {
    if (!row || typeof row.kind !== "string" || typeof row.id !== "string") return;
    const fields = typeof row.fields === "object" && row.fields !== null ? row.fields : {};
    const clocks = typeof row.clocks === "object" && row.clocks !== null ? row.clocks : {};
    this.rows.set(key(row.kind, row.id), { ...row, deleted: row.deleted === true, fields, clocks });
  }

  private touch(): void {
    this.overlay = undefined;
    this.version++;
  }

  // ── reads (rows with this tab's unacked ops on top) ──

  private overlaid(): Map<string, RegistryRow | undefined> {
    if (this.overlay) return this.overlay;
    const out = new Map<string, RegistryRow | undefined>();
    for (const batch of this.pending) {
      for (const op of batch.ops) {
        const k = key(op.kind, op.id);
        const current = out.has(k) ? out.get(k) : this.rows.get(k);
        out.set(k, mergeOp(current, op));
      }
    }
    this.overlay = out;
    return out;
  }

  /** The row as the UI should see it, tombstones included. */
  raw(kind: string, id: string): RegistryRow | undefined {
    const k = key(kind, id);
    const over = this.overlaid();
    return over.has(k) ? over.get(k) : this.rows.get(k);
  }

  /** A live row, or undefined when it is missing or deleted. */
  get(kind: string, id: string): RegistryRow | undefined {
    const row = this.raw(kind, id);
    return row && !row.deleted ? row : undefined;
  }

  /** The row exists as a tombstone: nothing else may bring it back. */
  isDeleted(kind: string, id: string): boolean {
    return this.raw(kind, id)?.deleted === true;
  }

  /** Every live row of a kind. */
  list(kind: string): RegistryRow[] {
    const over = this.overlaid();
    const out: RegistryRow[] = [];
    const prefix = `${kind}\u0000`;
    for (const [k, row] of this.rows) {
      if (!k.startsWith(prefix)) continue;
      const effective = over.has(k) ? over.get(k) : row;
      if (effective && !effective.deleted) out.push(effective);
    }
    for (const [k, row] of over) {
      if (k.startsWith(prefix) && !this.rows.has(k) && row && !row.deleted) out.push(row);
    }
    return out;
  }

  get rowCount(): number {
    return this.rows.size;
  }

  // ── writes ──

  /** Mint a clock that beats everything on `row`. */
  private clockFor(row: RegistryRow | undefined, now: number): string {
    this.hlc.observe(newestClock(row));
    return this.hlc.next(now);
  }

  /** Queue one user action as one batch. Returns the batch, to push when connected. */
  enqueue(build: (clock: (row: RegistryRow | undefined) => string) => Omit<RegistryOp, never>[], now: number): PendingBatch | undefined {
    const ops = build((row) => this.clockFor(row, now));
    if (ops.length === 0) return undefined;
    const batch: PendingBatch = { batch: `b-${this.hlc.next(now)}`, ops, inFlight: false };
    this.pending.push(batch);
    this.touch();
    return batch;
  }

  /**
   * `chats.lastSeenAt = at`: clears "Done" on every device. Skipped when the row is
   * missing or already seen at or after `at` (`set_chat_seen`, registry.rs:1325-1340).
   */
  markChatSeen(chatId: string, at: number, now: number): PendingBatch | undefined {
    const row = this.get("chats", chatId);
    if (!row) return undefined;
    const seen = row.fields.lastSeenAt;
    if (typeof seen === "number" && seen >= at) return undefined;
    return this.enqueue((clock) => [{ kind: "chats", id: chatId, op: "update", set: { lastSeenAt: at }, hlc: clock(row) }], now);
  }

  /** `chats.archived`: settle or reopen. Skipped when the row is missing or already so. */
  setChatArchived(chatId: string, archived: boolean, now: number): PendingBatch | undefined {
    const row = this.get("chats", chatId);
    if (!row) return undefined;
    if ((row.fields.archived === true) === archived) return undefined;
    return this.enqueue((clock) => [{ kind: "chats", id: chatId, op: "update", set: { archived }, hlc: clock(row) }], now);
  }

  /** Batches to send now; they are marked in flight. */
  takeUnsent(): PendingBatch[] {
    const out = this.pending.filter((b) => !b.inFlight);
    for (const b of out) b.inFlight = true;
    return out;
  }

  /** The socket dropped: everything pending goes again after the next state. Replays are no-ops. */
  resetInFlight(): void {
    for (const b of this.pending) b.inFlight = false;
  }

  /** The room acked a batch. Its merged rows arrived before the ack, so nothing flickers. */
  ack(batch: string): boolean {
    const at = this.pending.findIndex((b) => b.batch === batch);
    if (at < 0) return false;
    this.pending.splice(at, 1);
    this.touch();
    return true;
  }

  /**
   * An `error` frame carries no batch id, so a refused batch is never acked: drop the
   * oldest one in flight instead of replaying it forever.
   */
  dropOldestInFlight(): PendingBatch | undefined {
    const at = this.pending.findIndex((b) => b.inFlight);
    if (at < 0) return undefined;
    const [dropped] = this.pending.splice(at, 1);
    this.touch();
    return dropped;
  }

  get pendingCount(): number {
    return this.pending.length;
  }
}
