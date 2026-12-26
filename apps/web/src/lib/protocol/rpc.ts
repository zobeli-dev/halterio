// The engine RPC envelope (relay-surface §2.6, §2.7), client half, over any transport
// that carries one JSON line:
//   out  {id, method, params} | {id, cancel: true}
//   in   {id, ok} | {id, err} | {id, item}… {id, done: true}
// Ids start at 1 and are unique per connection. A stream ignores `ok` frames (the
// readiness frame of WatchCheckoutChangeRequest). No `done` follows a cancel. The host
// sets no deadline on a unary call, so every call here has one.

import { systemClock, type Clock } from "./clock";

export type RpcErrorKind =
  /** The host answered `err`. `message` is its text. */
  | "remote"
  /** The connection went away while the call was pending. */
  | "closed"
  /** The client-side deadline passed. */
  | "timeout";

/**
 * Whether a failed call certainly never reached the engine, so sending it again cannot
 * run it twice: it failed before a socket was ready (anything that is not an RpcError
 * from the client), or the socket refused the bytes. A call that was on the wire when the
 * connection dropped, or that timed out, may have been taken.
 */
export function neverSent(error: unknown): boolean {
  if (!(error instanceof RpcError)) return true;
  return error.kind === "closed" && error.message.endsWith("(send failed)");
}

export class RpcError extends Error {
  readonly kind: RpcErrorKind;
  readonly method: string;
  constructor(kind: RpcErrorKind, method: string, message: string) {
    super(message);
    this.name = "RpcError";
    this.kind = kind;
    this.method = method;
  }
}

export interface CallOptions {
  /** Default 30 s (the engine's own forward deadline). */
  timeoutMs?: number;
}

export interface StreamHandlers<T = unknown> {
  onItem(item: T): void;
  /** The stream is over: `done` (no error), an `err`, or the connection closed. Not called after `cancel()`. */
  onEnd(error?: RpcError): void;
}

export interface StreamHandle {
  readonly id: number;
  /** Tell the host to stop and drop local state. `onEnd` is not called. */
  cancel(): void;
}

interface Pending {
  method: string;
  ok?: (value: unknown) => void;
  fail: (error: RpcError) => void;
  item?: (value: unknown) => void;
  done?: () => void;
}

export const DEFAULT_CALL_TIMEOUT_MS = 30_000;

export class RpcClient {
  private nextId = 1;
  private readonly pending = new Map<number, Pending>();
  private closed: string | undefined;

  constructor(
    /** Send one envelope, already a single line of JSON. */
    private readonly send: (line: string) => void,
    private readonly clock: Clock = systemClock,
  ) {}

  /** Calls and streams that have not finished. */
  get pendingCount(): number {
    return this.pending.size;
  }

  call<T = unknown>(method: string, params?: unknown, options: CallOptions = {}): Promise<T> {
    return new Promise<T>((resolve, reject) => {
      if (this.closed !== undefined) {
        reject(new RpcError("closed", method, `connection closed (${this.closed})`));
        return;
      }
      const id = this.nextId++;
      const timeoutMs = options.timeoutMs ?? DEFAULT_CALL_TIMEOUT_MS;
      const timer = this.clock.setTimeout(() => {
        if (!this.pending.delete(id)) return;
        this.write({ id, cancel: true });
        reject(new RpcError("timeout", method, `${method} timed out after ${Math.round(timeoutMs / 1000)}s`));
      }, timeoutMs);
      const settle = () => {
        this.pending.delete(id);
        this.clock.clearTimeout(timer);
      };
      this.pending.set(id, {
        method,
        ok: (value) => {
          settle();
          resolve(value as T);
        },
        fail: (error) => {
          settle();
          reject(error);
        },
        // A stream method called as a unary call: its first item is the answer.
        item: (value) => {
          settle();
          this.write({ id, cancel: true });
          resolve(value as T);
        },
        done: () => {
          settle();
          resolve(undefined as T);
        },
      });
      if (!this.write(params === undefined ? { id, method } : { id, method, params })) {
        settle();
        reject(new RpcError("closed", method, "connection closed (send failed)"));
      }
    });
  }

  stream<T = unknown>(method: string, params: unknown, handlers: StreamHandlers<T>): StreamHandle {
    const id = this.nextId++;
    if (this.closed !== undefined) {
      const reason = this.closed;
      // Never synchronously: the caller has not stored the handle yet.
      this.clock.setTimeout(() => handlers.onEnd(new RpcError("closed", method, `connection closed (${reason})`)), 0);
      return { id, cancel: () => {} };
    }
    this.pending.set(id, {
      method,
      item: (value) => handlers.onItem(value as T),
      done: () => {
        this.pending.delete(id);
        handlers.onEnd();
      },
      fail: (error) => {
        this.pending.delete(id);
        handlers.onEnd(error);
      },
      // `ok` on a stream id is a readiness frame, not the end.
    });
    if (!this.write(params === undefined ? { id, method } : { id, method, params })) {
      this.pending.delete(id);
      this.clock.setTimeout(() => handlers.onEnd(new RpcError("closed", method, "connection closed (send failed)")), 0);
    }
    return {
      id,
      cancel: () => {
        if (this.pending.delete(id)) this.write({ id, cancel: true });
      },
    };
  }

  /** Feed the payload of one inbound `rpc` frame: one envelope, or several separated by newlines. */
  receive(text: string): void {
    for (const line of text.split("\n")) {
      if (line.trim() === "") continue;
      let frame: unknown;
      try {
        frame = JSON.parse(line);
      } catch {
        continue;
      }
      if (typeof frame !== "object" || frame === null) continue;
      const f = frame as Record<string, unknown>;
      if (typeof f.id !== "number") continue;
      const request = this.pending.get(f.id);
      if (!request) continue;
      if ("err" in f && f.err !== null && f.err !== undefined) {
        request.fail(new RpcError("remote", request.method, typeof f.err === "string" ? f.err : JSON.stringify(f.err)));
      } else if ("item" in f) {
        request.item?.(f.item);
      } else if (f.done === true) {
        request.done?.();
      } else if ("ok" in f) {
        request.ok?.(f.ok);
      }
    }
  }

  /** The connection is gone: fail every pending call and end every stream. Later calls fail at once. */
  close(reason: string): void {
    if (this.closed !== undefined) return;
    this.closed = reason;
    const all = [...this.pending.values()];
    this.pending.clear();
    for (const request of all) request.fail(new RpcError("closed", request.method, `connection closed (${reason})`));
  }

  private write(envelope: unknown): boolean {
    if (this.closed !== undefined) return false;
    try {
      this.send(JSON.stringify(envelope));
      return true;
    } catch {
      return false;
    }
  }
}
