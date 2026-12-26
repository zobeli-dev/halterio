// The demo's Halterio updates (apis/updates.ts): the Mac runs 0.5.0 and can update itself
// to 0.6.0 from here; build-box would need its own window, but it is offline, so like live
// it reports nothing. Cloud computers aren't asked. A session runs on the Mac, so the
// first `apply` (only if idle) is refused as busy; the second installs and restarts it.
//
// `?demoFail=` kinds:
//   update   the update fails on the computer

import { createStore, type ReadableStore, type Store } from "../../../store";
import { IDLE, LOADING, type Loadable } from "../../backend";
import { applyUpdateAction, type UpdatesApi, type UpdateStatus } from "../../apis/updates";
import { BackendError } from "../../errors";
import { BOX, MAC } from "../data";
import type { DemoApiDeps } from "./deps";

type Status = Loadable<UpdateStatus>;

const LATEST = "0.6.0";

export function updates(deps: DemoApiDeps): UpdatesApi {
  const statuses = new Map<string, UpdateStatus>([
    [MAC, { currentVersion: "0.5.0", latestVersion: LATEST, updateAvailable: true, remoteApply: true }],
    [BOX, { currentVersion: "0.5.0", latestVersion: LATEST, updateAvailable: true, remoteApply: false }],
  ]);
  const stores = new Map<string, Store<Status>>();
  const name = (deviceId: string) => deps.devices().find((d) => d.id === deviceId)?.name ?? "that computer";

  const open = (deviceId: string) =>
    createStore<Status>(IDLE, {
      onActive(store) {
        let live = true;
        const status = statuses.get(deviceId);
        if (!status || deps.presence(deviceId) !== "online") return;
        store.set(LOADING);
        void deps.later(() => statuses.get(deviceId), 200).then((now) => {
          if (live && now) store.set({ status: "ready", data: now });
        });
        return () => {
          live = false;
          store.set(IDLE);
        };
      },
    });
  const storeOf = (deviceId: string) => {
    let store = stores.get(deviceId);
    if (!store) {
      store = open(deviceId);
      stores.set(deviceId, store);
    }
    return store;
  };

  return {
    watch: (deviceId): ReadableStore<Status> => storeOf(deviceId),
    async apply(deviceId, opts = {}) {
      const action = applyUpdateAction(name(deviceId));
      deps.check(action, "update", "The download didn’t finish. Try again.");
      const status = statuses.get(deviceId);
      if (deps.presence(deviceId) !== "online") throw new BackendError("deviceOffline", action, { deviceName: name(deviceId) });
      if (!status?.remoteApply) throw new BackendError("rejected", action, { detail: "This install is not update-managed." });
      if (opts.onlyIfIdle && deviceId === MAC) throw new BackendError("busy", action, { deviceName: name(deviceId) });
      const version = status.installedVersion ?? status.latestVersion ?? status.currentVersion;
      await deps.later(null, 1_500);
      // The engine restarts: its stream drops, then comes back on the new version.
      const store = storeOf(deviceId);
      store.set({ status: "idle", data: status });
      const next: UpdateStatus = { ...status, currentVersion: version, updateAvailable: false };
      delete next.installedVersion;
      statuses.set(deviceId, next);
      void deps.sleep(2_500).then((ok) => {
        if (ok) store.set({ status: "ready", data: next });
      });
      return { version, how: "install" };
    },
  };
}
