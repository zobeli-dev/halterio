// The demo's dev servers (apis/servers.ts): Kestrel's sessions on the Mac run its web app
// (an agent started Vite) and its API (started by hand); Tidepool's run one docs server.
// Other sessions run none. A session whose computer isn't online lists nothing, as live.
//
// `?demoFail=` kinds:
//   servers   the session's computer can't list its servers

import { createStore, type ReadableStore } from "../../../store";
import { IDLE, LOADING, type Loadable } from "../../backend";
import { LOAD_SERVERS, sortServers, type DevServer, type ServersApi } from "../../apis/servers";
import { BackendError } from "../../errors";
import { SP_KESTREL, SP_TIDEPOOL } from "../data";
import type { DemoApiDeps } from "./deps";

type Servers = Loadable<readonly DevServer[]>;

const FIXTURES: Readonly<Record<string, readonly DevServer[]>> = {
  [SP_KESTREL]: [
    { id: "kestrel-web", port: 5173, name: "Vite", agent: true },
    { id: "kestrel-api", port: 8787, name: "Node HTTP server", agent: false, command: "node server" },
  ],
  [SP_TIDEPOOL]: [{ id: "tidepool-docs", port: 4321, name: "Astro", agent: true }],
};

export function servers(deps: DemoApiDeps): ServersApi {
  const stores = new Map<string, ReadableStore<Servers>>();
  const open = (chatId: string): ReadableStore<Servers> =>
    createStore<Servers>(IDLE, {
      onActive(store) {
        let live = true;
        const chat = deps.chat(chatId);
        if (!chat || deps.presence(chat.deviceId) !== "online") return;
        store.set(LOADING);
        (async () => {
          try {
            deps.check(LOAD_SERVERS, "servers");
            // An agent-started server belongs to the session that asks, as if its agent ran it.
            const started = Date.now() - 4 * 60_000;
            const fixtures = (FIXTURES[chat.spaceId ?? ""] ?? []).map((s) => (s.agent ? { ...s, chatId, startedAt: started } : s));
            const list = await deps.later(() => sortServers(fixtures), 220);
            if (live) store.set({ status: "ready", data: list });
          } catch (cause) {
            if (live) store.set({ status: "error", error: cause instanceof BackendError ? cause : new BackendError("unknown", LOAD_SERVERS) });
          }
        })();
        return () => {
          live = false;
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
