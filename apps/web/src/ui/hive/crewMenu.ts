// What a crew row offers (docs/design/hive.md §6; crates/ui/src/shell/hive/crew_menu.rs), in
// the bug's Overview and under the bug in the sidebar: open it beside the bug or as its own
// session, message it, stop it while it runs, release it from the crew, settle it. Each is a
// path the app already has: the side chat tab, the session's stop, the sidebar's settle with
// its undo.

import type { Backend } from "../../lib/backend/backend";
import type { ChatIndicator } from "../../lib/model/types";
import { navigate } from "../../app/router";
import { setDrawerOpen } from "../../app/layout";
import { toast, toastError, type IconName, type MenuItem } from "../primitives";
import { openSurface } from "../surfaces/open";
import { CREW_ACTION_LABEL, crewActions, type CrewAction } from "./logic";

const ICON: Record<CrewAction, IconName> = {
  openBeside: "split-columns",
  openAlone: "arrow-up-right",
  message: "chat-round-line",
  stop: "stop",
  release: "logout-2",
  settle: "check",
};

/** Open crew session `chatId` beside its bug `bugId`, as a click on its row does. */
export function openBeside(bugId: string, chatId: string): boolean {
  setDrawerOpen(false);
  return openSurface("sideChat", { chatId: bugId, params: { chatId } });
}

/** Beside the bug, with the keyboard in its composer (a tab made just now mounts its composer on a later frame). */
function message(bugId: string, chatId: string): void {
  if (!openBeside(bugId, chatId)) return;
  let tries = 0;
  const focus = () => {
    const input = document.querySelector<HTMLElement>(".rp .sc-conversation textarea");
    if (input) input.focus();
    else if (++tries < 10) requestAnimationFrame(focus);
  };
  requestAnimationFrame(focus);
}

/** A conversation row's menu (H13, threads.rs): Open, Stop while it runs or waits, Settle. */
export function threadMenuItems(chatId: string, status: ChatIndicator, backend: Backend): MenuItem[] {
  return [
    {
      id: "thread-open",
      label: "Open",
      icon: "arrow-up-right",
      onSelect: () => {
        setDrawerOpen(false);
        navigate({ name: "session", chatId });
      },
    },
    ...(status === "working" || status === "awaitingInput" ? [{ id: "thread-stop", label: "Stop", icon: "stop" as const, onSelect: () => void backend.session(chatId).stop().catch(toastError) }] : []),
    {
      id: "thread-settle",
      label: "Settle",
      icon: "check",
      onSelect: () =>
        void backend.setSettled(chatId, true).then(
          () => toast("Session settled", { action: { label: "Undo", run: () => void backend.setSettled(chatId, false).catch(toastError) } }),
          toastError,
        ),
    },
  ];
}

/** The crew row `chatId`'s menu, for a session in `status` in `bugId`'s crew. */
export function crewMenuItems(bugId: string, chatId: string, status: ChatIndicator, backend: Backend): MenuItem[] {
  const run: Record<CrewAction, () => void> = {
    openBeside: () => void openBeside(bugId, chatId),
    openAlone: () => {
      setDrawerOpen(false);
      navigate({ name: "session", chatId });
    },
    message: () => message(bugId, chatId),
    stop: () => void backend.session(chatId).stop().catch(toastError),
    release: () => void backend.hive.release(chatId).catch(toastError),
    settle: () =>
      void backend.setSettled(chatId, true).then(
        () => toast("Session settled", { action: { label: "Undo", run: () => void backend.setSettled(chatId, false).catch(toastError) } }),
        toastError,
      ),
  };
  const items: MenuItem[] = [];
  for (const action of crewActions(status)) {
    if (action === "release") items.push({ type: "separator" });
    items.push({ id: `crew-${action}`, label: CREW_ACTION_LABEL[action], icon: ICON[action], onSelect: run[action] });
  }
  return items;
}
