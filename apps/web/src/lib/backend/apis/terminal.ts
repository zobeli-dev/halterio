// The Terminal surface's calls: a shell on the session's computer, in the session's
// checkout (src/ui/surfaces/terminal). The desktop's terminal panel
// (crates/ui/src/terminal/panel.rs) over the same five engine methods
// (crates/rpc/src/lib.rs `methods::OPEN_TERMINAL` … `CLOSE_TERMINAL`; handlers in
// crates/engine/src/rpc.rs, PTYs in crates/engine/src/terminals.rs).
//
// Every call goes to the session's own computer ("host"): straight to it when its link is
// up, else through the home engine with `targetDeviceId` (terminals are forwardable).
// The account relay passes all five (`HostRelay::spawn` refuses none of them).
//
// What the engine keeps: a terminal's shell runs until its tab is closed (`close`) or the
// engine exits; detaching (a hidden pane, another session, a reload) leaves it running.
// It keeps the last 1 MB of output, numbered by `seq`, so `attach(afterSeq)` replays what a
// viewer has not seen. There is no call that lists terminals: the tab keeps the id.

import type { BackendError } from "../errors";

/** RPC: `OpenTerminal` reply (`TerminalSession`). */
export interface TerminalInfo {
  id: string;
  /** The working directory the shell started in: the session's checkout. */
  cwd: string;
  /** The shell's path or name ("/bin/zsh"). */
  shell: string;
}

/** One `SubscribeTerminal` item. `seq` counts up by one per item, per terminal. */
export type TerminalEvent =
  /** Output bytes (not necessarily valid UTF-8 on their own: feed them to the emulator as bytes). */
  | { type: "data"; seq: number; data: Uint8Array }
  /** The shell exited. The stream ends after it. */
  | { type: "exit"; seq: number; exitCode: number; signal?: string };

export interface TerminalAttachHandlers {
  /** A stream is starting (the first, or again after the link dropped). Items follow with `seq > afterSeq()`. */
  onOpen?(): void;
  onEvent(event: TerminalEvent): void;
  /**
   * The stream stopped. `willRetry` false: it will not come back on its own (the terminal
   * is gone: `error.code === "notFound"`). True: it resubscribes from `afterSeq()` when the
   * computer can be reached again.
   */
  onDown?(error: BackendError, willRetry: boolean): void;
}

export interface TerminalAttachment {
  /** Stop following (the shell keeps running). */
  stop(): void;
}

export interface TerminalApi {
  /**
   * Start a shell in the session's checkout. RPC: `OpenTerminal {chatId, cols, rows}`
   * (host). Rejects with `deviceOffline` / `noComputer` when nothing can reach the
   * computer. On a Cloud computer it wakes it (as the desktop's does).
   */
  open(chatId: string, size: { cols: number; rows: number }): Promise<TerminalInfo>;
  /**
   * Follow a terminal's output: what is left of its backlog after `afterSeq()`, then live.
   * Survives relay flaps (resubscribes with the then-current `afterSeq()`), and moves when
   * the route to the computer changes. RPC: `SubscribeTerminal {terminalId, afterSeq}` (host).
   */
  attach(chatId: string, terminalId: string, afterSeq: () => number, handlers: TerminalAttachHandlers): TerminalAttachment;
  /**
   * Send input bytes (keys, a paste, a terminal's query reply), at most 48 KiB per call:
   * the engine refuses more than 64 KiB (`MAX_INPUT_BYTES`). RPC: `WriteTerminal {terminalId, data: base64}` (host).
   */
  write(chatId: string, terminalId: string, data: Uint8Array): Promise<void>;
  /** RPC: `ResizeTerminal {terminalId, cols, rows}` (host). The engine clamps to 2–500 × 1–300. */
  resize(chatId: string, terminalId: string, size: { cols: number; rows: number }): Promise<void>;
  /** End the shell. RPC: `CloseTerminal {terminalId}` (host). */
  close(chatId: string, terminalId: string): Promise<void>;
}

/** Action phrases ("Couldn’t …"). */
export const TERMINAL_ACTION = {
  open: "open the terminal",
  attach: "connect to the terminal",
  write: "send what you typed to this terminal",
  resize: "resize the terminal",
  close: "close the terminal",
} as const;
