// Subagent: a subagent's transcript, live and read-only (Subagent.tsx). The desktop's
// subagent tab (crates/ui/src/shell.rs `add_subagent_surface`): opened from a spawn chip in
// a transcript, or from the side chat surface's list, never from the launcher.

import { lazy } from "react";
import { useBackend } from "../../../app/hooks";
import { findSubagent } from "../../../lib/model/subagents";
import { useStore } from "../../../lib/store";
import { registerSurface } from "../registered";
import { AVAILABLE, HIDDEN } from "../types";
import { parseSubagentParams, subagentKey, type SubagentParams } from "./logic";

registerSurface<SubagentParams>({
  id: "subagent",
  label: "Subagent",
  icon: "bot",
  launcher: false,
  multiple: true,
  instanceKey: subagentKey,
  availability: (context) => (context.kind === "session" ? AVAILABLE : HIDDEN),
  parseParams: parseSubagentParams,
  component: lazy(() => import("./Subagent")),
  keepMounted: true,
  useTab(_context, params) {
    const backend = useBackend();
    const status = useStore(backend.session(params.chatId).transcript, (t) => findSubagent(t.entries, params.ref)?.status);
    return {
      title: params.title,
      description: status === "failed" ? `Subagent: ${params.title}. Failed` : `Subagent: ${params.title}`,
      busy: status === "running",
    };
  },
});
