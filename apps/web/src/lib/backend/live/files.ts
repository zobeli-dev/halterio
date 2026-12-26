// Attachments to and from a computer (relay-surface §4.16), and a small loader for values
// fetched on demand.

import type { AttachmentChunk } from "../../model/types";
import { uuid } from "../../protocol/ids";
import { attachmentFits } from "../../model/view";
import { createStore, type Store } from "../../store";
import { ACTION, BackendError, userError, type Loadable } from "../backend";
import type { Core } from "./core";

/** 680 000 base64 characters: under the edge's 1 MiB message limit. A multiple of 3 bytes, so chunks encode on their own. */
export const UPLOAD_CHUNK_BYTES = 510_000;
const UPLOAD_WINDOW = 3;
const READ_CHUNK_LIMIT = 1_000;

export function toBase64(bytes: Uint8Array): string {
  let binary = "";
  for (let i = 0; i < bytes.length; i += 0x8000) binary += String.fromCharCode(...bytes.subarray(i, i + 0x8000));
  return btoa(binary);
}

export function fromBase64(text: string): Uint8Array {
  const binary = atob(text);
  const out = new Uint8Array(binary.length);
  for (let i = 0; i < binary.length; i++) out[i] = binary.charCodeAt(i);
  return out;
}

/**
 * `UploadChunk` × n (three in flight, each tried up to three times), then `UploadCommit`.
 * Any type of file; the engine keeps up to 32 MiB (`attachmentFits`).
 */
export async function uploadImage(core: Core, deviceId: string, file: Blob, fileName: string): Promise<{ path: string }> {
  const action = ACTION.attach;
  if (!attachmentFits(file.size)) throw new BackendError("rejected", action, { detail: "The file is larger than 32 MB." });
  const bytes = new Uint8Array(await file.arrayBuffer());
  const uploadId = uuid();
  const total = Math.max(1, Math.ceil(bytes.length / UPLOAD_CHUNK_BYTES));
  let next = 0;
  const worker = async (): Promise<void> => {
    for (;;) {
      const seq = next++;
      if (seq >= total) return;
      const data = toBase64(bytes.subarray(seq * UPLOAD_CHUNK_BYTES, (seq + 1) * UPLOAD_CHUNK_BYTES));
      for (let attempt = 1; ; attempt++) {
        try {
          // A stopped Cloud computer takes a while to start on the first chunk.
          await core.hostCall(deviceId, action, "UploadChunk", { uploadId, seq, data }, { timeoutMs: 90_000 });
          break;
        } catch (error) {
          const e = error as BackendError;
          if (attempt >= 3 || !(e.code === "connection" || e.code === "timeout")) throw e;
          await new Promise<void>((resolve) => core.clock.setTimeout(resolve, 50 * attempt * (seq + 1)));
        }
      }
    }
  };
  await Promise.all(Array.from({ length: Math.min(UPLOAD_WINDOW, total) }, worker));
  const reply = await core.hostCall<{ path?: unknown }>(deviceId, action, "UploadCommit", { uploadId, fileName }, { timeoutMs: 150_000 });
  if (typeof reply?.path !== "string") throw new BackendError("unknown", action, { raw: "UploadCommit answered without a path" });
  return { path: reply.path };
}

/**
 * The only types a fetched attachment keeps. Anything else (HTML, SVG, scripts) becomes
 * opaque bytes, so "Open image in new tab" can never render a page in this origin.
 */
const RASTER_IMAGE = /^image\/(png|jpeg|gif|webp|avif|bmp)$/i;

/** `ReadAttachmentChunk` from offset 0 until `done`. */
export async function readAttachment(core: Core, deviceId: string, path: string): Promise<Blob> {
  const action = ACTION.loadImage;
  const parts: Uint8Array[] = [];
  let offset = 0;
  let mimeType = "application/octet-stream";
  for (let i = 0; i < READ_CHUNK_LIMIT; i++) {
    const chunk = await core.hostCall<AttachmentChunk>(deviceId, action, "ReadAttachmentChunk", { path, offset });
    if (!chunk || typeof chunk.data !== "string") throw new BackendError("unknown", action, { raw: "ReadAttachmentChunk answered without data" });
    if (typeof chunk.mimeType === "string" && RASTER_IMAGE.test(chunk.mimeType)) mimeType = chunk.mimeType;
    try {
      parts.push(fromBase64(chunk.data));
    } catch (error) {
      throw userError(action, error);
    }
    if (chunk.done === true || typeof chunk.nextOffset !== "number" || chunk.nextOffset <= offset) return new Blob(parts as BlobPart[], { type: mimeType });
    offset = chunk.nextOffset;
  }
  throw new BackendError("rejected", action, { detail: "That image is too large to show here." });
}

// ───────────────────────────── loadables ─────────────────────────────

export interface LoadableStore<T> extends Store<Loadable<T>> {
  /** Fetch again now. Resolves when done; the outcome is in the store. */
  refresh(): Promise<void>;
}

export interface LoadableOptions<T> {
  action: string;
  fetch: () => Promise<T>;
  /** Called after each successful load, while the store has listeners: return ms until the next fetch, or undefined for none. */
  pollMs?: (data: T) => number | undefined;
  onData?: (data: T) => void;
}

const RETRY_FLOOR_MS = 3_000;
const RETRY_FLOOR_MAX_MS = 5 * 60_000;

/**
 * A value fetched when first subscribed. `data` survives a refresh and a failure. After a
 * failure it is fetched again when routing changes (a computer came online), at most
 * every 3 s.
 */
export function loadable<T>(core: Core, options: LoadableOptions<T>): LoadableStore<T> {
  let seq = 0;
  let active = false;
  let lastAttempt = Number.NEGATIVE_INFINITY;
  let inflight: Promise<void> | undefined;
  let timer: unknown;
  /** The failure not shown yet, while the app is still starting. */
  let held: BackendError | undefined;
  /** Failures in a row: each doubles the wait before a routing change may ask again. */
  let failures = 0;
  const floor = () => Math.min(RETRY_FLOOR_MAX_MS, RETRY_FLOOR_MS * 2 ** Math.max(0, failures - 1));

  const clearTimer = () => {
    if (timer !== undefined) core.clock.clearTimeout(timer);
    timer = undefined;
  };

  const load = (): Promise<void> => {
    if (inflight) return inflight;
    const mine = ++seq;
    clearTimer();
    lastAttempt = core.clock.now();
    const before = store.get();
    if (before.status !== "ready") store.set({ status: "loading", data: before.data });
    const run = options.fetch().then(
      (data) => {
        if (mine !== seq) return;
        options.onData?.(data);
        failures = 0;
        store.set({ status: "ready", data });
        const again = active ? options.pollMs?.(data) : undefined;
        if (again !== undefined) timer = core.clock.setTimeout(() => void load(), again);
      },
      (error: unknown) => {
        if (mine !== seq) return;
        const e = userError(options.action, error);
        failures++;
        if (e.code === "noComputer" || e.code === "signedOut") {
          // Nothing was asked: look again as soon as a computer shows up.
          lastAttempt = Number.NEGATIVE_INFINITY;
          // Still starting: the list of computers has not arrived, so this is not an answer yet.
          if (!core.workspace.get().loaded) {
            held = e;
            store.set({ status: "loading", data: store.get().data });
            return;
          }
        }
        store.set({ status: "error", data: store.get().data, error: e });
      },
    );
    const tracked: Promise<void> = run.finally(() => {
      if (inflight === tracked) inflight = undefined;
    });
    inflight = tracked;
    return tracked;
  };

  const store = createStore<Loadable<T>>(
    { status: "idle" },
    {
      lingerMs: 2_000,
      onActive: () => {
        active = true;
        void load();
        const unlisten = core.onRouting(() => {
          const status = store.get().status;
          const waiting = lastAttempt === Number.NEGATIVE_INFINITY;
          if (inflight || (status !== "error" && status !== "idle" && !(status === "loading" && waiting))) return;
          // It failed for want of a computer: asking again is pointless until one is there.
          if (waiting && core.homeId === null) {
            if (status === "loading" && held && core.workspace.get().loaded) store.set({ status: "error", data: store.get().data, error: held });
            return;
          }
          if (core.clock.now() - lastAttempt < floor()) {
            if (timer === undefined) {
              timer = core.clock.setTimeout(() => {
                timer = undefined;
                if (active && store.get().status === "error") void load();
              }, floor() - (core.clock.now() - lastAttempt));
            }
            return;
          }
          void load();
        });
        return () => {
          active = false;
          unlisten();
          clearTimer();
        };
      },
    },
  ) as LoadableStore<T>;
  store.refresh = () => {
    inflight = undefined;
    return load();
  };
  return store;
}
