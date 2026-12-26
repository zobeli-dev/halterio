// One terminal tab's life, without the DOM: open, attach, feed output to the emulator,
// send input, resize, reconnect. Terminal.tsx gives it an xterm; tests give it a fake.
//
// Rules from the desktop's terminal panel (crates/ui/src/terminal/panel.rs):
//   - OpenTerminal, then SubscribeTerminal from `afterSeq` (the last item shown); a stream
//     that drops resubscribes from there, so a relay flap loses nothing the engine kept.
//   - Keys coalesce for 12 ms before one WriteTerminal; writes go one at a time, in order.
//     A write that fails is told once (a toast), not printed into the terminal, until one
//     gets through again.
//   - Resizes debounce 80 ms; the emulator resizes at once.
//   - Exit appends "[process exited N]", dimmed, and stops.
// Web additions:
//   - An open that fails, and a terminal the engine no longer has, are told once, in the
//     strip above the terminal (Terminal.tsx) with its action, not also in the terminal.
//   - A fresh emulator reattaching to a shell it did not open (a reload, coming back to the
//     session) replays the engine's backlog from seq 0. The emulator answers queries it
//     parses (cursor position, device attributes); answers to queries in that backlog are
//     dropped, or they would be typed into the shell. A shell this controller opened gets
//     every answer: its first output is new, and a shell asking at startup (fish's device
//     attributes, a prompt that wants the cursor position) waits for the reply.
//   - Flow control: output the emulator has not parsed yet is bounded. Past the high mark
//     the stream stops; below the low mark it resubscribes, and the engine replays what
//     it still has. Output it no longer has is skipped, with a note.
//   - A terminal the engine no longer has (closed elsewhere, the engine restarted) ends
//     with a note; "New terminal" starts another in the same tab.

import type { BackendError } from "../../../lib/backend/backend";
import type { TerminalApi, TerminalAttachment, TerminalEvent, TerminalInfo } from "../../../lib/backend/apis/terminal";
import { createStore, type ReadableStore } from "../../../lib/store";

export const COALESCE_MS = 12;
/** Bytes per WriteTerminal: the engine refuses more than 64 KiB (`MAX_INPUT_BYTES`). */
export const MAX_WRITE_BYTES = 48 * 1024;
export const RESIZE_DEBOUNCE_MS = 80;
/** Output handed to the emulator and not parsed yet: stop the stream above this… */
export const HIGH_WATER_BYTES = 2 * 1024 * 1024;
/** …and resubscribe below this. */
export const LOW_WATER_BYTES = 256 * 1024;
/** A fresh attach's backlog arrives as a burst: it ends at the first pause this long… */
export const REPLAY_QUIET_MS = 150;
/** …or this long after the stream opened, whichever comes first. */
export const REPLAY_MAX_MS = 3_000;
/** A stream that stays up this long with nothing to say is live (an idle shell). */
export const LIVE_AFTER_MS = 800;

/** What the emulator must do. xterm's `Terminal` fits. */
export interface EmulatorLike {
  write(data: Uint8Array | string, callback?: () => void): void;
  reset(): void;
  readonly cols: number;
  readonly rows: number;
}

export interface Clock {
  now(): number;
  setTimeout(fn: () => void, ms: number): unknown;
  clearTimeout(handle: unknown): void;
}

const systemClock: Clock = {
  now: () => Date.now(),
  setTimeout: (fn, ms) => setTimeout(fn, ms),
  clearTimeout: (handle) => clearTimeout(handle as ReturnType<typeof setTimeout>),
};

export type TerminalPhase =
  /** No shell yet: waiting to open one (the computer is not reachable yet). */
  | { kind: "idle" }
  | { kind: "opening" }
  /** Attached; the stream has not opened yet. */
  | { kind: "connecting" }
  | { kind: "live" }
  /** The stream dropped and will come back on its own. */
  | { kind: "down"; error: BackendError }
  | { kind: "exited"; code: number }
  /** The engine no longer has this terminal. */
  | { kind: "ended" }
  /** Opening failed. */
  | { kind: "failed"; error: BackendError };

export interface ControllerOptions {
  api: TerminalApi;
  chatId: string;
  emulator: EmulatorLike;
  /** The tab's terminal id changed (persist it in the tab's params). Null: none. */
  onTerminalId(id: string | null, info?: TerminalInfo): void;
  /** Typing did not reach the terminal. Called once per outage. */
  onWriteFailed(error: BackendError): void;
  /** The tab was closed while OpenTerminal was in flight: close what it opened. */
  isClosed?(): boolean;
  clock?: Clock;
}

const enc = new TextEncoder();

export const dim = (text: string): string => `\r\n\x1b[90m${text}\x1b[0m\r\n`;
/** The desktop's trailer (`exit_message`). */
export const exitLine = (code: number): string => dim(`[process exited ${code}]`);
export const SKIPPED_LINE = dim("[Some output was skipped.]");
export const MISSED_LINE = dim("[Reconnected. Some output from while the connection was down isn’t shown.]");

interface Pending {
  bytes: number;
  replay: boolean;
}

export class TerminalController {
  private readonly api: TerminalApi;
  private readonly chatId: string;
  private readonly emulator: EmulatorLike;
  private readonly clock: Clock;
  private readonly store = createStore<TerminalPhase>({ kind: "idle" });

  private terminalId: string | null = null;
  private attachment: TerminalAttachment | undefined;
  /** The last item handed to the emulator. 0 = none: a fresh emulator. */
  private lastSeq = 0;
  private disposed = false;
  /** Bumped by every open, so a superseded open's reply does nothing. */
  private epoch = 0;
  /** The shell was opened by this controller: its output is new, never a backlog to replay. */
  private openedHere = false;

  // ── output ──
  private readonly pending: Pending[] = [];
  private pendingBytes = 0;
  private paused = false;
  /** Why the next stream starts after `lastSeq`: flow control, or the stream dropped. Null: a fresh attach. */
  private resumeReason: "pause" | "drop" | null = null;
  /** A stream opened and nothing has gone wrong since: shown as live after a moment. */
  private liveTimer: unknown;
  private replaying = false;
  private replayQuiet: unknown;
  private replayEnd: unknown;

  // ── input ──
  private outbox: Uint8Array[] = [];
  private outboxBytes = 0;
  private flushTimer: unknown;
  private writing = false;
  private writeFailed = false;

  // ── size ──
  private resizeTimer: unknown;
  private sentSize = "";

  constructor(private readonly options: ControllerOptions) {
    this.api = options.api;
    this.chatId = options.chatId;
    this.emulator = options.emulator;
    this.clock = options.clock ?? systemClock;
  }

  get phase(): ReadableStore<TerminalPhase> {
    return this.store;
  }

  get id(): string | null {
    return this.terminalId;
  }

  /** Reattach to a terminal the tab already has. */
  attachTo(terminalId: string): void {
    if (this.disposed) return;
    this.terminalId = terminalId;
    this.openedHere = false;
    // Whatever size the shell had (another viewer, an earlier visit), it gets this one.
    this.sentSize = "";
    this.attach();
    this.resized();
  }

  /** Start a shell in the session's checkout. */
  async open(): Promise<void> {
    if (this.disposed) return;
    const epoch = ++this.epoch;
    this.store.set({ kind: "opening" });
    let info: TerminalInfo;
    try {
      info = await this.api.open(this.chatId, { cols: this.emulator.cols, rows: this.emulator.rows });
    } catch (error) {
      if (this.disposed || epoch !== this.epoch) return;
      this.store.set({ kind: "failed", error: error as BackendError });
      return;
    }
    if (this.options.isClosed?.() || epoch !== this.epoch) {
      // The tab was closed, or a newer open replaced this one: nobody will show this shell.
      this.api.close(this.chatId, info.id).catch(() => {});
      return;
    }
    // Kept even when the pane went away meanwhile, so the tab reattaches when it shows again.
    this.options.onTerminalId(info.id, info);
    if (this.disposed) return;
    this.terminalId = info.id;
    this.openedHere = true;
    this.sentSize = `${this.emulator.cols}x${this.emulator.rows}`;
    this.attach();
  }

  /** Clear the screen and start a new shell in this tab (after an exit or an end). */
  async restart(): Promise<void> {
    if (this.disposed) return;
    this.stopStream();
    this.resumeReason = null;
    this.paused = false;
    const old = this.terminalId;
    this.terminalId = null;
    this.lastSeq = 0;
    this.outbox = [];
    this.outboxBytes = 0;
    this.writeFailed = false;
    this.emulator.reset();
    this.options.onTerminalId(null);
    // A shell that exited is still held by the engine for a while: let it go.
    if (old !== null) this.api.close(this.chatId, old).catch(() => {});
    await this.open();
  }

  /**
   * The computer looks reachable again (its presence came back): resubscribe now instead
   * of waiting out the stream's backoff, which grew while it was away.
   */
  retryNow(): void {
    if (this.disposed || this.terminalId === null || this.paused) return;
    if (this.store.get().kind !== "down") return;
    this.attach();
  }

  /** Stop following and drop timers. The shell keeps running (detach is not close). */
  dispose(): void {
    if (this.disposed) return;
    this.disposed = true;
    this.stopStream();
    for (const t of [this.flushTimer, this.resizeTimer, this.replayQuiet, this.replayEnd, this.liveTimer]) if (t !== undefined) this.clock.clearTimeout(t);
  }

  // ───────────────────────────── output ─────────────────────────────

  private attach(): void {
    const id = this.terminalId;
    if (id === null || this.disposed) return;
    this.stopStream();
    if (this.store.get().kind !== "down") this.store.set({ kind: "connecting" });
    this.attachment = this.api.attach(this.chatId, id, () => this.lastSeq, {
      onOpen: () => this.streamOpened(),
      onEvent: (event) => this.onEvent(event),
      onDown: (error, willRetry) => {
        if (this.disposed) return;
        if (!willRetry && error.code === "notFound") {
          this.ended();
          return;
        }
        const phase = this.store.get().kind;
        if (phase === "exited" || phase === "ended") return;
        this.resumeReason = "drop";
        this.endReplay();
        this.cancelLiveTimer();
        this.store.set({ kind: "down", error });
      },
    });
  }

  private stopStream(): void {
    this.attachment?.stop();
    this.attachment = undefined;
    this.cancelLiveTimer();
  }

  private cancelLiveTimer(): void {
    if (this.liveTimer !== undefined) this.clock.clearTimeout(this.liveTimer);
    this.liveTimer = undefined;
  }

  private streamOpened(): void {
    if (this.disposed) return;
    // A fresh emulator on a shell it did not open gets the backlog first: its query
    // answers are not wanted. A shell opened here has no backlog, only new output.
    if (this.lastSeq === 0 && this.resumeReason === null && !this.openedHere) this.beginReplay();
    // An idle shell sends nothing: call the stream live once it has stayed up a moment
    // (a refused subscribe fails at once, and would only flicker).
    this.cancelLiveTimer();
    this.liveTimer = this.clock.setTimeout(() => {
      this.liveTimer = undefined;
      const kind = this.store.get().kind;
      if (kind === "connecting" || kind === "down") this.store.set({ kind: "live" });
    }, LIVE_AFTER_MS);
  }

  private beginReplay(): void {
    this.replaying = true;
    if (this.replayEnd !== undefined) this.clock.clearTimeout(this.replayEnd);
    this.replayEnd = this.clock.setTimeout(() => this.endReplay(), REPLAY_MAX_MS);
    this.armReplayQuiet();
  }

  private armReplayQuiet(): void {
    if (this.replayQuiet !== undefined) this.clock.clearTimeout(this.replayQuiet);
    this.replayQuiet = this.clock.setTimeout(() => this.endReplay(), REPLAY_QUIET_MS);
  }

  private endReplay(): void {
    this.replaying = false;
    for (const t of [this.replayQuiet, this.replayEnd]) if (t !== undefined) this.clock.clearTimeout(t);
    this.replayQuiet = this.replayEnd = undefined;
  }

  /** One stream item. Public for tests. */
  onEvent(event: TerminalEvent): void {
    if (this.disposed) return;
    // Already shown (a resubscribe overlapping what arrived): skip.
    if (event.seq <= this.lastSeq) return;
    const kind = this.store.get().kind;
    if (kind === "down" || kind === "connecting") {
      this.cancelLiveTimer();
      this.store.set({ kind: "live" });
    }
    if (this.lastSeq > 0 && event.seq > this.lastSeq + 1) {
      // The engine no longer had what came between: say so.
      this.emit(this.resumeReason === "drop" ? MISSED_LINE : SKIPPED_LINE, false);
    }
    this.resumeReason = null;
    this.lastSeq = event.seq;
    if (this.replaying) this.armReplayQuiet();
    if (event.type === "data") {
      this.emit(event.data, this.replaying);
      return;
    }
    this.endReplay();
    this.emit(exitLine(event.exitCode), false);
    this.stopStream();
    this.store.set({ kind: "exited", code: event.exitCode });
  }

  private emit(data: Uint8Array | string, replay: boolean): void {
    const bytes = typeof data === "string" ? data.length : data.length;
    const entry: Pending = { bytes, replay };
    this.pending.push(entry);
    this.pendingBytes += bytes;
    this.emulator.write(data, () => this.parsed(entry));
    if (!this.paused && this.pendingBytes > HIGH_WATER_BYTES && this.attachment) {
      this.paused = true;
      this.stopStream();
    }
  }

  private parsed(entry: Pending): void {
    const at = this.pending.indexOf(entry);
    if (at >= 0) this.pending.splice(at, 1);
    this.pendingBytes -= entry.bytes;
    if (this.paused && this.pendingBytes < LOW_WATER_BYTES && !this.disposed) {
      this.paused = false;
      const kind = this.store.get().kind;
      if (kind !== "exited" && kind !== "ended") {
        this.resumeReason = "pause";
        this.attach();
      }
    }
  }

  /** Output the emulator has been given and not parsed yet, in bytes (for tests and the flood check). */
  get backlogBytes(): number {
    return this.pendingBytes;
  }

  get streamPaused(): boolean {
    return this.paused;
  }

  private ended(): void {
    this.endReplay();
    this.stopStream();
    this.store.set({ kind: "ended" });
  }

  // ───────────────────────────── input ─────────────────────────────

  /**
   * Bytes for the shell. `fromUser` false: the emulator's own answer to a query it parsed,
   * dropped while it is parsing the backlog of a fresh attach.
   */
  input(data: string | Uint8Array, fromUser: boolean): void {
    if (this.disposed) return;
    const kind = this.store.get().kind;
    if (kind === "exited" || kind === "ended" || kind === "failed") return;
    if (!fromUser && this.pending[0]?.replay === true) return;
    if (!fromUser && this.replaying && this.pending.length === 0) return;
    const bytes = typeof data === "string" ? enc.encode(data) : data;
    if (bytes.length === 0) return;
    this.outbox.push(bytes);
    this.outboxBytes += bytes.length;
    if (this.flushTimer === undefined && !this.writing) this.flushTimer = this.clock.setTimeout(() => this.flush(), COALESCE_MS);
  }

  private flush(): void {
    this.flushTimer = undefined;
    if (this.disposed || this.writing || this.outboxBytes === 0) return;
    const id = this.terminalId;
    if (id === null) {
      // OpenTerminal still in flight: keep the keys and look again shortly.
      const kind = this.store.get().kind;
      if (kind === "opening" || kind === "idle") this.flushTimer = this.clock.setTimeout(() => this.flush(), 50);
      return;
    }
    const chunk = this.take(MAX_WRITE_BYTES);
    this.writing = true;
    this.api.write(this.chatId, id, chunk).then(
      () => {
        this.writing = false;
        this.writeFailed = false;
        if (this.outboxBytes > 0) this.flush();
      },
      (error: BackendError) => {
        this.writing = false;
        // What was typed during the outage is dropped, as on the desktop.
        this.outbox = [];
        this.outboxBytes = 0;
        if (this.disposed) return;
        const kind = this.store.get().kind;
        if (kind === "exited" || kind === "ended") return;
        if (!this.writeFailed) {
          this.writeFailed = true;
          this.options.onWriteFailed(error);
        }
      },
    );
  }

  /** Up to `max` bytes off the front of the outbox, in order. */
  private take(max: number): Uint8Array {
    const total = Math.min(max, this.outboxBytes);
    const out = new Uint8Array(total);
    let at = 0;
    while (at < total) {
      const head = this.outbox[0] as Uint8Array;
      const n = Math.min(head.length, total - at);
      out.set(head.subarray(0, n), at);
      at += n;
      if (n === head.length) this.outbox.shift();
      else this.outbox[0] = head.subarray(n);
    }
    this.outboxBytes -= total;
    return out;
  }

  // ───────────────────────────── size ─────────────────────────────

  /** The emulator was resized (it already shows the new size): tell the shell, debounced. */
  resized(): void {
    if (this.disposed) return;
    if (this.resizeTimer !== undefined) this.clock.clearTimeout(this.resizeTimer);
    this.resizeTimer = this.clock.setTimeout(() => {
      this.resizeTimer = undefined;
      const id = this.terminalId;
      const kind = this.store.get().kind;
      if (id === null || kind === "exited" || kind === "ended") return;
      // The size at send time: later resizes inside the window win.
      const size = { cols: this.emulator.cols, rows: this.emulator.rows };
      const key = `${size.cols}x${size.rows}`;
      if (key === this.sentSize) return;
      this.sentSize = key;
      this.api.resize(this.chatId, id, size).catch(() => {
        // Sent again with the next resize or reattach.
        this.sentSize = "";
      });
    }, RESIZE_DEBOUNCE_MS);
  }
}
