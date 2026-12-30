import type { ReactNode } from "react";
import { Link } from "../../app/router";
import { UNKNOWN_SESSION } from "../../lib/model/continuation";
import { Tooltip } from "../primitives";

/** Another session's title: a link while that session is in this app, else plain text that says why it isn't. */
export function SessionLink({ chatId, known, children }: { chatId: string; known: boolean; children: ReactNode }) {
  if (known) {
    return (
      <Link className="session-link" to={{ name: "session", chatId }}>
        {children}
      </Link>
    );
  }
  return (
    <Tooltip label={UNKNOWN_SESSION} side="top">
      <span className="session-link-gone" tabIndex={0}>
        {children}
      </span>
    </Tooltip>
  );
}
