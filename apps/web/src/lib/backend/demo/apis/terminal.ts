// DemoBackend: the Terminal surface's calls (../../apis/terminal.ts) over a scripted shell
// (../fixtures/terminal-shell.ts). Terminals live as long as the demo backend, keep a
// bounded backlog numbered by `seq` and replay it on attach, as the engine does
// (crates/engine/src/terminals.rs), so a pane that remounts (hidden and shown again, or
// another session and back) reattaches with its output. A page reload starts a new demo
// backend without them: a stored terminal tab then reads "This terminal is no longer
// running" with New terminal. Reattaching after a reload needs a real engine (the rig).
//
// Failure kinds (`?demoFail=`): `terminal` (opening and typing fail), `terminalScope` (the
// computer refuses the shell because this browser hasn't been allowed terminals there, as a
// computer that takes the browser over Direct Link does by default).
// `?demoConn=none` makes every call reject with `noComputer`; a session whose computer is
// offline rejects with `deviceOffline`, and an attached stream waits for it.

import { BackendError, userError } from "../../errors";
import { TERMINAL_ACTION, type TerminalApi, type TerminalAttachHandlers, type TerminalEvent } from "../../apis/terminal";
import { FakeShell } from "../fixtures/terminal-shell";
import type { DemoApiDeps } from "./deps";

/** The engine's replay window. */
const MAX_BACKLOG_BYTES = 1024 * 1024;
const RETRY_MS = 2_000;

interface DemoTerminal {
  id: string;
  chatId: string;
  shell: FakeShell;
  seq: number;
  backlog: TerminalEvent[];
  backlogBytes: number;
  exited: boolean;
  watchers: Set<(event: TerminalEvent) => void>;
}

const FAIL_DETAIL = "The shell couldn’t start: zsh isn’t installed on that computer.";

export function terminal(deps: DemoApiDeps): TerminalApi {
  const terminals = new Map<string, DemoTerminal>();
  let next = 1;

  const emit = (t: DemoTerminal, event: TerminalEvent) => {
    t.backlog.push(event);
    t.backlogBytes += event.type === "data" ? event.data.length : 16;
    while (t.backlogBytes > MAX_BACKLOG_BYTES && t.backlog.length > 1) {
      const dropped = t.backlog.shift() as TerminalEvent;
      t.backlogBytes -= dropped.type === "data" ? dropped.data.length : 16;
    }
    for (const w of [...t.watchers]) w(event);
    if (event.type === "exit") {
      t.exited = true;
      t.watchers.clear();
    }
  };

  const hostOnline = (chatId: string): boolean => {
    const chat = deps.chat(chatId);
    return chat !== undefined && deps.presence(chat.deviceId) === "online";
  };

  const find = (terminalId: string, action: string): DemoTerminal => {
    const t = terminals.get(terminalId);
    if (!t) throw new BackendError("notFound", action, { raw: "Terminal not found" });
    return t;
  };

  return {
    async open(chatId, size) {
      const action = TERMINAL_ACTION.open;
      deps.check(action, "terminal", FAIL_DETAIL);
      deps.checkHost(chatId, action);
      const chat = deps.chat(chatId);
      if (!chat) throw new BackendError("notFound", action);
      await deps.sleep(220);
      if (deps.failing("terminalScope")) {
        throw userError(action, new Error("OpenTerminal needs the terminal scope"), { deviceName: deps.devices().find((d) => d.id === chat.deviceId)?.name });
      }
      const id = `demo-term-${next++}`;
      const t: DemoTerminal = {
        id,
        chatId,
        seq: 0,
        backlog: [],
        backlogBytes: 0,
        exited: false,
        watchers: new Set(),
        shell: undefined as unknown as FakeShell,
      };
      const cwd = chat.cwd ?? "/Users/mara";
      t.shell = new FakeShell({
        cwd,
        branch: chat.branch,
        now: deps.now,
        sleep: deps.sleep,
        emit: (data) => emit(t, { type: "data", seq: ++t.seq, data }),
        exit: (exitCode) => emit(t, { type: "exit", seq: ++t.seq, exitCode }),
      });
      t.shell.resize(size.cols, size.rows);
      terminals.set(id, t);
      t.shell.start();
      return { id, cwd, shell: "/bin/zsh" };
    },

    attach(chatId, terminalId, afterSeq, handlers: TerminalAttachHandlers) {
      let stopped = false;
      let watcher: ((event: TerminalEvent) => void) | undefined;
      let timer: ReturnType<typeof setTimeout> | undefined;
      const detach = () => {
        const t = terminals.get(terminalId);
        if (watcher) t?.watchers.delete(watcher);
        watcher = undefined;
      };
      const start = () => {
        timer = undefined;
        if (stopped) return;
        try {
          deps.check(TERMINAL_ACTION.attach);
          deps.checkHost(chatId, TERMINAL_ACTION.attach);
        } catch (error) {
          handlers.onDown?.(error as BackendError, true);
          timer = setTimeout(start, RETRY_MS);
          return;
        }
        const t = terminals.get(terminalId);
        if (!t) {
          stopped = true;
          handlers.onDown?.(new BackendError("notFound", TERMINAL_ACTION.attach, { raw: "Terminal not found" }), false);
          return;
        }
        handlers.onOpen?.();
        const after = afterSeq();
        for (const event of t.backlog) if (event.seq > after) handlers.onEvent(event);
        if (t.exited) return;
        watcher = (event) => {
          if (!stopped) handlers.onEvent(event);
        };
        t.watchers.add(watcher);
        // The computer going offline drops the stream, as the relay does.
        const poll = () => {
          if (stopped || !watcher) return;
          if (!hostOnline(chatId)) {
            detach();
            handlers.onDown?.(new BackendError("deviceOffline", TERMINAL_ACTION.attach, { deviceName: deps.devices().find((d) => d.id === deps.chat(chatId)?.deviceId)?.name }), true);
            timer = setTimeout(start, RETRY_MS);
            return;
          }
          timer = setTimeout(poll, RETRY_MS);
        };
        timer = setTimeout(poll, RETRY_MS);
      };
      // Never synchronously: the caller has not stored the handle yet.
      queueMicrotask(start);
      return {
        stop() {
          stopped = true;
          if (timer !== undefined) clearTimeout(timer);
          detach();
        },
      };
    },

    async write(chatId, terminalId, data) {
      const action = TERMINAL_ACTION.write;
      deps.check(action, "terminal", FAIL_DETAIL);
      deps.checkHost(chatId, action);
      const t = find(terminalId, action);
      if (t.exited) throw new BackendError("rejected", action, { detail: "Terminal has exited." });
      t.shell.input(data);
    },

    async resize(chatId, terminalId, size) {
      deps.checkHost(chatId, TERMINAL_ACTION.resize);
      find(terminalId, TERMINAL_ACTION.resize).shell.resize(size.cols, size.rows);
    },

    async close(_chatId, terminalId) {
      const t = find(terminalId, TERMINAL_ACTION.close);
      terminals.delete(terminalId);
      t.shell.dispose();
      t.watchers.clear();
    },
  };
}
