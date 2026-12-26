// Terminal: a shell on the session's computer, in the session's checkout (Terminal.tsx).
// The desktop's right-pane terminal (crates/ui/src/terminal/panel.rs, embedded): every
// "Terminal" from the launcher or "+" opens another one; a tab's title is what the shell
// set (OSC 0/2), else "Terminal", "Terminal 2"…; closing the tab ends the shell, while
// hiding the pane, switching sessions or reloading only detaches from it.

import { lazy } from "react";
import { HIDDEN, AVAILABLE, type SurfaceParams } from "../types";
import { registerSurface } from "../registered";
import { tabClosed, useTitle } from "./live-tabs";

/** `terminalId`: the engine's terminal id, once one is open. Not secret: it only names a shell to the engine that holds it. */
export type TerminalParams = SurfaceParams & { readonly terminalId?: string };

const ID_RE = /^[A-Za-z0-9_.:-]{1,128}$/;

/** Stored or passed params: an optional terminal id that looks like one. */
export function parseTerminalParams(raw: SurfaceParams): TerminalParams | undefined {
  const id = raw.terminalId;
  if (id === undefined || id === null) return {};
  return typeof id === "string" && ID_RE.test(id) ? { terminalId: id } : {};
}

registerSurface<TerminalParams>({
  id: "terminal",
  label: "Terminal",
  icon: "terminal",
  shortcut: "T",
  multiple: true,
  // A session's surface. Whether its computer is reachable is shown inside the tab, as the
  // transcript shows it, so a terminal keeps what it has loaded while the computer is away.
  availability: (context) => (context.kind === "session" ? AVAILABLE : HIDDEN),
  parseParams: parseTerminalParams,
  component: lazy(() => import("./Terminal")),
  useTab(_context, params) {
    const title = useTitle(params.terminalId);
    return title ? { title, description: `Terminal: ${title}` } : {};
  },
  wantsWidth: 560,
  keepMounted: true,
  // Every terminal tab: one with a shell holds it, and one still opening will. Dropping
  // the tab to make room would leave the shell running on the computer with no tab to
  // close it, counting against the engine's 32 terminals.
  holds: () => true,
  onClose({ context, params, tabKey, backend }) {
    tabClosed(context.key, tabKey);
    if (context.kind !== "session" || params.terminalId === undefined) return;
    backend.terminal.close(context.chatId, params.terminalId).catch(() => {
      // Gone already, or the computer is away: the engine ends it when it exits.
    });
  },
});
