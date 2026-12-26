// Sandbox: the session's Cloud sandbox (docs/design/cloud-sandboxes.md §10.7), the machine
// its agent runs builds, tests and servers on: its state and hours, held changes, public
// ports, and its runs with their output (Sandbox.tsx). Offered only for a session that has
// one; the line above the composer and the transcript's command cards open it.

import { lazy } from "react";
import { liveSandboxes, sandboxBusy, sandboxLine, sandboxStateLabel } from "../../../lib/model/cloud-sandbox";
import { registerSurface } from "../registered";
import type { SurfaceParams } from "../types";
import { sandboxAvailability } from "./logic";

registerSurface({
  id: "sandbox",
  label: "Sandbox",
  icon: "sandbox",
  shortcut: "X",
  availability: sandboxAvailability,
  // `focus: "held"` scrolls to the held changes; `run` expands one run; `sandbox` picks one
  // of the session's sandboxes by name (absent or "": its first). Params given replace the
  // tab's, so `sandbox: ""` opens the first even where the tab showed another.
  parseParams: (raw: SurfaceParams) => raw,
  component: lazy(() => import("./Sandbox")),
  useTab(context) {
    const record = context.kind === "session" ? context.session?.sandbox : undefined;
    if (!record) return {};
    // Its host asleep or offline: nothing moves, so nothing spins.
    const online = context.device === undefined || context.device.presence === "online";
    // Several: what the line says ("3 sandboxes · 2 running"), and a spinner while any moves.
    const live = liveSandboxes(record);
    if (live.length > 1) return { description: sandboxLine(record).lead, busy: online && live.some((s) => sandboxBusy(s.state)) };
    return { description: `Sandbox, ${sandboxStateLabel(record.state).replace(/…$/, "")}`, busy: online && sandboxBusy(record.state) };
  },
  wantsWidth: 560,
});
