// LiveBackend: the Terminal surface's calls (../../apis/terminal.ts) over the session's
// computer, as the desktop's terminal panel makes them (crates/ui/src/terminal/panel.rs).

import { BackendError } from "../../errors";
import { TERMINAL_ACTION, type TerminalApi, type TerminalEvent, type TerminalInfo } from "../../apis/terminal";
import { fromBase64, toBase64 } from "../files";
import type { LiveApiDeps } from "./deps";

/** Parse one `SubscribeTerminal` item (`TerminalEvent` in crates/proto/src/entities.rs). Undefined = not one. */
export function parseTerminalEvent(item: unknown): TerminalEvent | undefined {
  if (typeof item !== "object" || item === null) return undefined;
  const e = item as Record<string, unknown>;
  const seq = e.seq;
  if (typeof seq !== "number" || !Number.isSafeInteger(seq) || seq < 0) return undefined;
  if (e.type === "data" && typeof e.data === "string") {
    try {
      return { type: "data", seq, data: fromBase64(e.data) };
    } catch {
      return undefined;
    }
  }
  if (e.type === "exit" && typeof e.exitCode === "number") {
    return typeof e.signal === "string" ? { type: "exit", seq, exitCode: e.exitCode, signal: e.signal } : { type: "exit", seq, exitCode: e.exitCode };
  }
  return undefined;
}

function parseInfo(reply: unknown): TerminalInfo {
  const r = (typeof reply === "object" && reply !== null ? reply : {}) as Record<string, unknown>;
  if (typeof r.id !== "string" || r.id === "") throw new BackendError("unknown", TERMINAL_ACTION.open, { raw: "OpenTerminal: no id" });
  return { id: r.id, cwd: typeof r.cwd === "string" ? r.cwd : "", shell: typeof r.shell === "string" ? r.shell : "" };
}

/** The engine's words for a terminal it no longer has (crates/engine/src/terminals.rs). */
const GONE = /terminal not found|terminal has exited/i;

export function terminal({ core }: LiveApiDeps): TerminalApi {
  const hostOf = (chatId: string): string | undefined => core.workspace.get().byId.get(chatId)?.deviceId ?? core.localChats.get(chatId)?.deviceId;
  const need = (chatId: string, action: string): string => {
    const host = hostOf(chatId);
    if (host !== undefined) return host;
    if (core.auth.get().status !== "signedIn") throw new BackendError("signedOut", action);
    throw new BackendError("notFound", action);
  };
  const call = async <T>(chatId: string, action: string, method: string, params: Record<string, unknown>): Promise<T> => {
    const host = need(chatId, action);
    return core.hostCall<T>(host, action, method, params);
  };

  return {
    async open(chatId, size) {
      const reply = await call<unknown>(chatId, TERMINAL_ACTION.open, "OpenTerminal", { chatId, cols: size.cols, rows: size.rows });
      return parseInfo(reply);
    },

    attach(chatId, terminalId, afterSeq, handlers) {
      const stream = core.stream<unknown>({
        method: "SubscribeTerminal",
        params: () => ({ terminalId, afterSeq: afterSeq() }),
        route: () => {
          const host = hostOf(chatId);
          return host === undefined ? undefined : core.routeTo(host, "host");
        },
        onOpen: handlers.onOpen,
        onItem: (item) => {
          const event = parseTerminalEvent(item);
          if (!event) return;
          handlers.onEvent(event);
          // The stream ends after Exit; do not resubscribe to a shell that is over.
          if (event.type === "exit") stream.stop();
        },
        onDown: (error, willRetry) => {
          const raw = error.message;
          if (GONE.test(raw)) {
            stream.stop();
            handlers.onDown?.(new BackendError("notFound", TERMINAL_ACTION.attach, { raw }), false);
            return;
          }
          handlers.onDown?.(core.toError(TERMINAL_ACTION.attach, error, hostOf(chatId)), willRetry);
        },
        onNoRoute: () => {
          const host = hostOf(chatId);
          handlers.onDown?.(core.noRoute(TERMINAL_ACTION.attach, host), true);
        },
      });
      return { stop: () => stream.stop() };
    },

    async write(chatId, terminalId, data) {
      await call(chatId, TERMINAL_ACTION.write, "WriteTerminal", { terminalId, data: toBase64(data) });
    },

    async resize(chatId, terminalId, size) {
      await call(chatId, TERMINAL_ACTION.resize, "ResizeTerminal", { terminalId, cols: size.cols, rows: size.rows });
    },

    async close(chatId, terminalId) {
      await call(chatId, TERMINAL_ACTION.close, "CloseTerminal", { terminalId });
    },
  };
}
