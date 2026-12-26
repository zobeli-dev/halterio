import { describe, expect, test } from "bun:test";
import { BackendError } from "../../../lib/backend/backend";
import type { TerminalApi, TerminalAttachHandlers, TerminalEvent, TerminalInfo } from "../../../lib/backend/apis/terminal";
import {
  COALESCE_MS,
  HIGH_WATER_BYTES,
  LIVE_AFTER_MS,
  MAX_WRITE_BYTES,
  MISSED_LINE,
  REPLAY_QUIET_MS,
  RESIZE_DEBOUNCE_MS,
  SKIPPED_LINE,
  TerminalController,
  exitLine,
  type Clock,
  type EmulatorLike,
} from "./controller";

const enc = new TextEncoder();
const dec = new TextDecoder();

class FakeClock implements Clock {
  t = 0;
  private timers: { at: number; fn: () => void; id: number }[] = [];
  private next = 1;
  now = () => this.t;
  setTimeout = (fn: () => void, ms: number) => {
    const id = this.next++;
    this.timers.push({ at: this.t + ms, fn, id });
    return id;
  };
  clearTimeout = (id: unknown) => {
    this.timers = this.timers.filter((t) => t.id !== id);
  };
  advance(ms: number) {
    const end = this.t + ms;
    for (;;) {
      this.timers.sort((a, b) => a.at - b.at);
      const t = this.timers[0];
      if (!t || t.at > end) break;
      this.timers.shift();
      this.t = t.at;
      t.fn();
    }
    this.t = end;
  }
}

/** An emulator that parses only when told to. */
class FakeEmulator implements EmulatorLike {
  cols = 80;
  rows = 24;
  out = "";
  queue: { data: Uint8Array | string; done?: () => void }[] = [];
  resets = 0;
  write(data: Uint8Array | string, done?: () => void) {
    this.queue.push({ data, done });
  }
  reset() {
    this.resets++;
    this.out = "";
  }
  /** Parse everything queued; `onParse` runs inside each chunk's parse, like xterm answering a query. */
  parse(onParse?: (text: string) => void) {
    while (this.queue.length > 0) {
      const item = this.queue.shift() as { data: Uint8Array | string; done?: () => void };
      const text = typeof item.data === "string" ? item.data : dec.decode(item.data);
      this.out += text;
      onParse?.(text);
      item.done?.();
    }
  }
}

interface Attached {
  terminalId: string;
  afterSeq: () => number;
  handlers: TerminalAttachHandlers;
  stopped: boolean;
}

class FakeApi implements TerminalApi {
  opens: { chatId: string; size: { cols: number; rows: number } }[] = [];
  attaches: Attached[] = [];
  writes: string[] = [];
  resizes: { cols: number; rows: number }[] = [];
  closes: string[] = [];
  openReply: () => Promise<TerminalInfo> = async () => ({ id: `t${this.opens.length}`, cwd: "/w", shell: "/bin/zsh" });
  writeReply: () => Promise<void> = async () => {};
  async open(chatId: string, size: { cols: number; rows: number }) {
    this.opens.push({ chatId, size });
    return this.openReply();
  }
  attach(_chatId: string, terminalId: string, afterSeq: () => number, handlers: TerminalAttachHandlers) {
    const a: Attached = { terminalId, afterSeq, handlers, stopped: false };
    this.attaches.push(a);
    return { stop: () => void (a.stopped = true) };
  }
  async write(_c: string, _id: string, data: Uint8Array) {
    this.writes.push(dec.decode(data));
    return this.writeReply();
  }
  async resize(_c: string, _id: string, size: { cols: number; rows: number }) {
    this.resizes.push(size);
  }
  async close(_c: string, id: string) {
    this.closes.push(id);
  }
  get last(): Attached {
    return this.attaches.at(-1) as Attached;
  }
}

const data = (seq: number, text: string): TerminalEvent => ({ type: "data", seq, data: enc.encode(text) });
const flush = () => new Promise((r) => setTimeout(r, 0));

function setup() {
  const clock = new FakeClock();
  const api = new FakeApi();
  const emulator = new FakeEmulator();
  const ids: (string | null)[] = [];
  const failures: BackendError[] = [];
  let closed = false;
  const c = new TerminalController({
    api,
    chatId: "chat-1",
    emulator,
    clock,
    onTerminalId: (id) => ids.push(id),
    onWriteFailed: (e) => failures.push(e),
    isClosed: () => closed,
  });
  return { c, api, emulator, clock, ids, failures, close: () => (closed = true) };
}

describe("TerminalController", () => {
  test("opens with the emulator's size, records the id and attaches from seq 0", async () => {
    const { c, api, ids } = setup();
    await c.open();
    expect(api.opens).toEqual([{ chatId: "chat-1", size: { cols: 80, rows: 24 } }]);
    expect(ids).toEqual(["t1"]);
    expect(api.last.terminalId).toBe("t1");
    expect(api.last.afterSeq()).toBe(0);
    expect(c.phase.get().kind).toBe("connecting");
  });

  test("an open that fails reads failed with the sentence, and prints nothing in the terminal", async () => {
    const { c, api, emulator } = setup();
    api.openReply = async () => {
      throw new BackendError("deviceOffline", "open the terminal", { deviceName: "Studio" });
    };
    await c.open();
    emulator.parse();
    const phase = c.phase.get();
    expect(phase.kind).toBe("failed");
    expect(phase.kind === "failed" && phase.error.message).toBe("Couldn’t open the terminal because Studio is offline.");
    // The strip above the terminal says it, once.
    expect(emulator.out).toBe("");
  });

  test("a tab closed while OpenTerminal was in flight closes the shell it got", async () => {
    const { c, api, ids, close } = setup();
    let release: (info: TerminalInfo) => void = () => {};
    api.openReply = () => new Promise((r) => (release = r));
    const opening = c.open();
    close();
    c.dispose();
    release({ id: "late", cwd: "/w", shell: "zsh" });
    await opening;
    expect(api.closes).toEqual(["late"]);
    expect(ids).toEqual([]);
    expect(api.attaches.length).toBe(0);
  });

  test("a pane hidden while OpenTerminal was in flight keeps the id for later", async () => {
    const { c, api, ids } = setup();
    let release: (info: TerminalInfo) => void = () => {};
    api.openReply = () => new Promise((r) => (release = r));
    const opening = c.open();
    c.dispose();
    release({ id: "kept", cwd: "/w", shell: "zsh" });
    await opening;
    expect(ids).toEqual(["kept"]);
    expect(api.closes).toEqual([]);
    expect(api.attaches.length).toBe(0);
  });

  test("output goes to the emulator in order; duplicates from a resubscribe are skipped", () => {
    const { c, api, emulator } = setup();
    c.attachTo("t9");
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(1, "a"));
    api.last.handlers.onEvent(data(2, "b"));
    api.last.handlers.onEvent(data(2, "b"));
    api.last.handlers.onEvent(data(1, "a"));
    emulator.parse();
    expect(emulator.out).toBe("ab");
    expect(api.last.afterSeq()).toBe(2);
    expect(c.phase.get().kind).toBe("live");
  });

  test("an idle stream reads live after a moment; a drop reads down and resumes from the last seq", () => {
    const { c, api, clock, emulator } = setup();
    c.attachTo("t1");
    api.last.handlers.onOpen?.();
    expect(c.phase.get().kind).toBe("connecting");
    clock.advance(LIVE_AFTER_MS);
    expect(c.phase.get().kind).toBe("live");
    api.last.handlers.onEvent(data(1, "x"));
    api.last.handlers.onDown?.(new BackendError("connection", "connect to the terminal"), true);
    expect(c.phase.get().kind).toBe("down");
    // The routed stream resubscribes on its own, asking for what came after.
    api.last.handlers.onOpen?.();
    expect(api.last.afterSeq()).toBe(1);
    api.last.handlers.onEvent(data(2, "y"));
    emulator.parse();
    expect(emulator.out).toBe("xy");
    expect(c.phase.get().kind).toBe("live");
  });

  test("retryNow resubscribes at once while down, and only then", () => {
    const { c, api } = setup();
    c.attachTo("t1");
    c.retryNow();
    expect(api.attaches.length).toBe(1);
    api.last.handlers.onEvent(data(1, "x"));
    api.last.handlers.onDown?.(new BackendError("deviceOffline", "connect to the terminal"), true);
    c.retryNow();
    expect(api.attaches.length).toBe(2);
    expect(api.attaches[0]?.stopped).toBe(true);
    expect(api.last.afterSeq()).toBe(1);
  });

  test("output the engine no longer had after a drop is noted once, as a reconnect", () => {
    const { c, api, emulator } = setup();
    c.attachTo("t1");
    api.last.handlers.onEvent(data(1, "x"));
    api.last.handlers.onDown?.(new BackendError("connection", "connect to the terminal"), true);
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(7, "z"));
    api.last.handlers.onEvent(data(8, "w"));
    emulator.parse();
    expect(emulator.out).toBe(`x${MISSED_LINE}zw`);
  });

  test("a fresh attach that starts mid-backlog is not a gap", () => {
    const { c, api, emulator } = setup();
    c.attachTo("t1");
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(500, "tail"));
    emulator.parse();
    expect(emulator.out).toBe("tail");
  });

  test("the emulator's answers to queries in the replayed backlog are dropped; typing is not", async () => {
    const { c, api, emulator, clock } = setup();
    c.attachTo("t1");
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(1, "old prompt \x1b[6n"));
    // xterm answers the cursor-position query while it parses the backlog.
    emulator.parse((text) => {
      if (text.includes("\x1b[6n")) c.input("\x1b[5;1R", false);
    });
    c.input("ls\r", true);
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual(["ls\r"]);
    // After the burst, a live query is answered.
    clock.advance(REPLAY_QUIET_MS);
    api.last.handlers.onEvent(data(2, "\x1b[6n"));
    emulator.parse((text) => {
      if (text.includes("\x1b[6n")) c.input("\x1b[9;1R", false);
    });
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual(["ls\r", "\x1b[9;1R"]);
  });

  test("a shell this controller opened gets its startup queries answered; no backlog is replayed", async () => {
    const { c, api, emulator, clock } = setup();
    await c.open();
    api.last.handlers.onOpen?.();
    // The shell's first output asks for the cursor position (a prompt, fish's DA1).
    api.last.handlers.onEvent(data(1, "\x1b[6n"));
    emulator.parse((text) => {
      if (text.includes("\x1b[6n")) c.input("\x1b[1;1R", false);
    });
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual(["\x1b[1;1R"]);
    // The same after "New terminal".
    api.last.handlers.onEvent({ type: "exit", seq: 2, exitCode: 0 });
    emulator.parse();
    await c.restart();
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(1, "\x1b[c"));
    emulator.parse((text) => {
      if (text.includes("\x1b[c")) c.input("\x1b[?1;2c", false);
    });
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual(["\x1b[1;1R", "\x1b[?1;2c"]);
  });

  test("keys coalesce for 12 ms into one write, and big pastes go in chunks, in order", async () => {
    const { c, api, clock } = setup();
    c.attachTo("t1");
    c.input("a", true);
    c.input("b", true);
    clock.advance(COALESCE_MS - 1);
    expect(api.writes).toEqual([]);
    clock.advance(1);
    await flush();
    expect(api.writes).toEqual(["ab"]);
    const big = "x".repeat(MAX_WRITE_BYTES * 2 + 10);
    c.input(big, true);
    clock.advance(COALESCE_MS);
    for (let i = 0; i < 5; i++) await flush();
    expect(api.writes.slice(1).map((w) => w.length)).toEqual([MAX_WRITE_BYTES, MAX_WRITE_BYTES, 10]);
  });

  test("keys typed before the shell opened wait for it", async () => {
    const { c, api, clock } = setup();
    let release: (info: TerminalInfo) => void = () => {};
    api.openReply = () => new Promise((r) => (release = r));
    const opening = c.open();
    c.input("early", true);
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual([]);
    release({ id: "t1", cwd: "/w", shell: "zsh" });
    await opening;
    clock.advance(50);
    await flush();
    expect(api.writes).toEqual(["early"]);
  });

  test("a failed write is told once per outage", async () => {
    const { c, api, clock, failures } = setup();
    c.attachTo("t1");
    api.writeReply = async () => {
      throw new BackendError("connection", "send what you typed to this terminal");
    };
    for (const key of ["a", "b", "c"]) {
      c.input(key, true);
      clock.advance(COALESCE_MS);
      await flush();
      await flush();
    }
    expect(failures.length).toBe(1);
    api.writeReply = async () => {};
    c.input("d", true);
    clock.advance(COALESCE_MS);
    await flush();
    await flush();
    api.writeReply = async () => {
      throw new BackendError("connection", "send what you typed to this terminal");
    };
    c.input("e", true);
    clock.advance(COALESCE_MS);
    await flush();
    await flush();
    expect(failures.length).toBe(2);
  });

  test("resizes debounce 80 ms and send the size at that time, once", async () => {
    const { c, api, clock, emulator } = setup();
    await c.open();
    emulator.cols = 100;
    c.resized();
    clock.advance(40);
    emulator.cols = 120;
    emulator.rows = 30;
    c.resized();
    clock.advance(RESIZE_DEBOUNCE_MS);
    expect(api.resizes).toEqual([{ cols: 120, rows: 30 }]);
    c.resized();
    clock.advance(RESIZE_DEBOUNCE_MS);
    expect(api.resizes.length).toBe(1);
  });

  test("a reattach sends this page's size", () => {
    const { c, api, clock } = setup();
    c.attachTo("t1");
    clock.advance(RESIZE_DEBOUNCE_MS);
    expect(api.resizes).toEqual([{ cols: 80, rows: 24 }]);
  });

  test("exit prints the desktop's trailer, stops the stream and ignores keys", async () => {
    const { c, api, emulator, clock } = setup();
    c.attachTo("t1");
    api.last.handlers.onEvent({ type: "exit", seq: 1, exitCode: 2 });
    emulator.parse();
    expect(emulator.out).toBe(exitLine(2));
    expect(emulator.out).toContain("[process exited 2]");
    expect(api.last.stopped).toBe(true);
    expect(c.phase.get()).toEqual({ kind: "exited", code: 2 });
    c.input("x", true);
    clock.advance(COALESCE_MS);
    await flush();
    expect(api.writes).toEqual([]);
  });

  test("a terminal the engine no longer has ends (the strip says so); restart opens a new one in the tab", async () => {
    const { c, api, emulator, ids } = setup();
    c.attachTo("gone");
    api.last.handlers.onDown?.(new BackendError("notFound", "connect to the terminal"), false);
    emulator.parse();
    expect(emulator.out).toBe("");
    expect(c.phase.get().kind).toBe("ended");
    await c.restart();
    expect(emulator.resets).toBe(1);
    expect(ids).toEqual([null, "t1"]);
    expect(api.closes).toEqual(["gone"]);
    expect(api.last.terminalId).toBe("t1");
    expect(api.last.afterSeq()).toBe(0);
  });

  test("flow control: the stream stops past the high mark and resumes below the low mark", () => {
    const { c, api, emulator } = setup();
    c.attachTo("t1");
    api.last.handlers.onOpen?.();
    const chunk = "y\n".repeat(256 * 1024); // 512 KiB
    let seq = 0;
    while (!api.last.stopped) api.last.handlers.onEvent(data(++seq, chunk));
    expect(c.backlogBytes).toBeGreaterThan(HIGH_WATER_BYTES);
    expect(c.streamPaused).toBe(true);
    const before = api.attaches.length;
    emulator.parse();
    expect(c.streamPaused).toBe(false);
    expect(api.attaches.length).toBe(before + 1);
    expect(api.last.afterSeq()).toBe(seq);
    // What the engine dropped meanwhile is noted as skipped.
    api.last.handlers.onOpen?.();
    api.last.handlers.onEvent(data(seq + 40, "later"));
    const before2 = emulator.out.length;
    emulator.parse();
    expect(emulator.out.slice(before2)).toBe(`${SKIPPED_LINE}later`);
    expect(c.backlogBytes).toBe(0);
  });

  test("dispose detaches without closing the shell", async () => {
    const { c, api } = setup();
    await c.open();
    c.dispose();
    expect(api.last.stopped).toBe(true);
    expect(api.closes).toEqual([]);
  });
});
