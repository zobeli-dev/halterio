// The line above the composer of a session whose work went on as a new session on another
// computer (DAN-130, docs/design/continue-on-another-computer.md §9). The title opens that
// session while it is in this app. Messages can still be sent here. Dismiss is for good, on
// every device.

import { useState } from "react";
import { useBackend, useWorkspace } from "../../app/hooks";
import { linkCopy, wentOn } from "../../lib/model/continuation";
import { shallowEqual } from "../../lib/store";
import { Button, Icon, toastError } from "../primitives";
import { SessionLink } from "../transcript/SessionLink";

export function ContinuedTray({ chatId }: { chatId: string }) {
  const backend = useBackend();
  const link = useWorkspace((ws) => {
    const chat = ws.byId.get(chatId)?.chat;
    return chat && wentOn(chat, ws.sessions);
  }, shallowEqual);
  const copy = useWorkspace((ws) => link && linkCopy(ws, link), shallowEqual);
  const [busy, setBusy] = useState(false);
  if (!link || !copy) return null;
  const dismiss = () => {
    setBusy(true);
    backend
      .dismissContinuation(chatId, link)
      .catch(toastError)
      .finally(() => setBusy(false));
  };
  return (
    <div className="cmp-tray cmp-continued" role="status">
      <Icon name="arrow-right" size={13} />
      <span className="cmp-continued-text">
        This work went on in “
        <SessionLink chatId={link.chatId} known={copy.known}>
          {copy.title}
        </SessionLink>
        ” on {copy.computer}
      </span>
      <Button size="sm" variant="ghost" disabled={busy} onClick={dismiss}>
        Dismiss
      </Button>
    </div>
  );
}
