// The session's dev servers over the account relay (../../apis/servers.ts).
//
// `WatchPreviews` answers from the engine it is asked: its own discovery, filtered to the
// session's folder. It is not forwarded (crates/engine/src/rpc.rs `forwardable`), and a
// home engine asked about another computer's session would answer with what it tunnels to
// itself, so the stream only runs over a direct link to the session's computer.

import { createStore, type ReadableStore } from "../../../store";
import { IDLE, LOADING, type Loadable } from "../../backend";
import { LOAD_SERVERS, parseServers, type DevServer, type ServersApi } from "../../apis/servers";
import type { RoutedStream } from "../core";
import type { LiveApiDeps } from "./deps";

/** Keep a stream across a quick remount (switching tabs and back). */
const LINGER_MS = 5_000;

type Servers = Loadable<readonly DevServer[]>;

const same = (a: Servers, b: Servers) =>
  a.status === b.status && a.error === b.error && JSON.stringify(a.data ?? null) === JSON.stringify(b.data ?? null);

export function servers({ core }: LiveApiDeps): ServersApi {
  const stores = new Map<string, ReadableStore<Servers>>();

  const open = (chatId: string): ReadableStore<Servers> =>
    createStore<Servers>(IDLE, {
      equals: same,
      lingerMs: LINGER_MS,
      onActive(store) {
        let host: string | undefined;
        let stream: RoutedStream | undefined;
        const follow = () => {
          const deviceId = core.workspace.get().byId.get(chatId)?.deviceId;
          if (stream && deviceId === host) return;
          host = deviceId;
          stream?.stop();
          stream = undefined;
          if (deviceId === undefined) {
            store.set(IDLE);
            return;
          }
          stream = core.stream<unknown>({
            method: "WatchPreviews",
            params: () => ({ chatId }),
            route: () => {
              const route = core.routeTo(deviceId, "host");
              return route && route.target === undefined ? route : undefined;
            },
            onOpen: () => {
              if (store.get().status !== "ready") store.set(LOADING);
            },
            onItem: (item) => store.set({ status: "ready", data: parseServers(item) }),
            onDown: (cause, willRetry) => {
              const last = store.get().data;
              if (last && willRetry) return;
              store.set({ status: "error", ...(last ? { data: last } : {}), error: core.toError(LOAD_SERVERS, cause, deviceId) });
            },
            onNoRoute: () => store.set(IDLE),
          });
        };
        const unlisten = core.workspace.subscribe(follow);
        follow();
        return () => {
          unlisten();
          stream?.stop();
          stream = undefined;
          host = undefined;
          store.set(IDLE);
        };
      },
    });

  return {
    watch(chatId) {
      let store = stores.get(chatId);
      if (!store) {
        store = open(chatId);
        stores.set(chatId, store);
      }
      return store;
    },
  };
}
