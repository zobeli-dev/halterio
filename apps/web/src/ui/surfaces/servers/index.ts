// Servers: the dev servers running in the session's project on its computer (Servers.tsx).
// The desktop lists them in the session card's Servers section.

import { lazy } from "react";
import { useBackend } from "../../../app/hooks";
import { IDLE } from "../../../lib/backend/backend";
import type { DevServer } from "../../../lib/backend/apis/servers";
import { constantStore, useStore, type ReadableStore } from "../../../lib/store";
import type { Loadable } from "../../../lib/backend/backend";
import { registerSurface } from "../registered";
import { serversAvailability } from "./logic";

const NONE: ReadableStore<Loadable<readonly DevServer[]>> = constantStore(IDLE);

registerSurface({
  id: "servers",
  label: "Servers",
  icon: "globe",
  shortcut: "R",
  availability: serversAvailability,
  component: lazy(() => import("./Servers")),
  useTab(context) {
    const backend = useBackend();
    const count = useStore(context.kind === "session" ? backend.servers.watch(context.chatId) : NONE, (s) => s.data?.length ?? 0);
    return count > 0 ? { hint: String(count), description: `Servers, ${count} running` } : {};
  },
});
