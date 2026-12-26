// What a LiveBackend surface API is built from (./index.ts, backend.ts `SurfaceApis`).

import type { LiveCatalog } from "../catalog";
import type { LiveCloud } from "../cloud";
import type { Core } from "../core";
import type { Sessions } from "../session";

export interface LiveApiDeps {
  /** Sign-in, sockets, routing: `homeCall`, `hostCall` (with `targetDeviceId` forwarding), `stream…`, `workspace`. */
  core: Core;
  /** Session handles, as `backend.session(chatId)` returns them. */
  sessions: Sessions;
  catalog(deviceId: string): LiveCatalog;
  cloud: LiveCloud;
}
