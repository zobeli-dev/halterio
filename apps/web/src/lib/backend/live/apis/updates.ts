// Halterio updates on the person's computers over the account relay (../../apis/updates.ts).
//
// Both calls go to the computer itself: straight over its own link when this browser has
// one, else through the home engine with `targetDeviceId` (crates/engine/src/rpc.rs
// `forwardable` lists both). `ApplyUpdate` restarts that computer's engine, so its stream
// drops and comes back; the last status stays shown meanwhile.

import { createStore, type ReadableStore } from "../../../store";
import { IDLE, LOADING, type Loadable } from "../../backend";
import { APPLY_UPDATE_TIMEOUT_MS, applyUpdateAction, loadUpdatesAction, parseApplyResult, parseUpdateStatus, type UpdatesApi, type UpdateStatus } from "../../apis/updates";
import type { LiveApiDeps } from "./deps";

/** Keep a stream across a quick remount (switching pages and back). */
const LINGER_MS = 5_000;

type Status = Loadable<UpdateStatus>;

const same = (a: Status, b: Status) => a.status === b.status && a.error === b.error && JSON.stringify(a.data ?? null) === JSON.stringify(b.data ?? null);

export function updates({ core }: LiveApiDeps): UpdatesApi {
  const stores = new Map<string, ReadableStore<Status>>();
  const nameOf = (deviceId: string) => core.deviceName(deviceId) ?? "that computer";

  const open = (deviceId: string): ReadableStore<Status> =>
    createStore<Status>(IDLE, {
      equals: same,
      lingerMs: LINGER_MS,
      onActive(store) {
        const stream = core.stream<unknown>({
          method: "UpdateStatus",
          params: () => ({}),
          route: () => core.routeTo(deviceId, "host"),
          onOpen: () => {
            if (store.get().status !== "ready") store.set(LOADING);
          },
          onItem: (item) => {
            const data = parseUpdateStatus(item);
            if (data) store.set({ status: "ready", data });
          },
          onDown: (cause, willRetry) => {
            const last = store.get().data;
            if (last && willRetry) return;
            store.set({ status: "error", ...(last ? { data: last } : {}), error: core.toError(loadUpdatesAction(nameOf(deviceId)), cause, deviceId) });
          },
          // Offline: keep what it said last, so "Updating…" can wait for it to come back.
          onNoRoute: () => {
            const last = store.get().data;
            store.set(last ? { status: "idle", data: last } : IDLE);
          },
        });
        return () => {
          stream.stop();
          store.set(IDLE);
        };
      },
    });

  return {
    watch(deviceId) {
      let store = stores.get(deviceId);
      if (!store) {
        store = open(deviceId);
        stores.set(deviceId, store);
      }
      return store;
    },
    async apply(deviceId, opts = {}) {
      const params = opts.onlyIfIdle ? { onlyIfIdle: true } : {};
      const reply = await core.hostCall<unknown>(deviceId, applyUpdateAction(nameOf(deviceId)), "ApplyUpdate", params, { timeoutMs: APPLY_UPDATE_TIMEOUT_MS });
      return parseApplyResult(reply);
    },
  };
}
