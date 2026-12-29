// The buttons of ./starters.ts, under a bug's first reply: a click sends the line as the
// person's own message.

import { useState } from "react";
import type { SessionHandle, TranscriptState } from "../../lib/backend/backend";
import type { SessionView } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { DEFAULT_CONFIG } from "../composer/Composer";
import { toastError } from "../primitives";
import { startersToShow } from "./starters";
import "./hive.css";

export function Starters({ handle, view, template, state }: { handle: SessionHandle; view: SessionView; template: string | undefined; state: TranscriptState }) {
  const queued = useStore(handle.queue, (q) => q.items.length);
  const [sending, setSending] = useState(false);
  const lines = startersToShow({ template, entries: state.entries, pendingSends: state.pendingSends.length, queued, indicator: view.indicator });
  if (lines.length === 0 || state.historyPending) return null;
  return (
    <div className="hive-starters" role="group" aria-label="First jobs" data-nocopy="">
      {lines.map((text) => (
        <button
          key={text}
          type="button"
          className="hive-starter"
          disabled={sending}
          onClick={() => {
            setSending(true);
            handle
              .send({ text, config: view.chat.config ?? DEFAULT_CONFIG })
              .catch(toastError)
              .finally(() => setSending(false));
          }}
        >
          {text}
        </button>
      ))}
    </div>
  );
}
