// The sandbox line above the composer (docs/design/cloud-sandboxes.md §10.3, §10.7): what
// the session's sandbox is doing, in one line, from its synced record. The line opens the
// Sandbox surface; Stop stops the run going now. Held changes get a short line of their
// own with why (the host's words, cut to the line) and Review. A deleted sandbox reads
// quietly, with the host's message and nothing to press but the line itself. A session
// with several sandboxes gets one line that counts them ("3 sandboxes · 2 running"; no Stop:
// the surface has each); held changes of all of them count together, and Review opens the
// first that holds some. Nothing here takes focus by itself.

import { useState } from "react";
import { useBackend, useNow } from "../../app/hooks";
import { durationText, heldLine, middleTruncate, sandboxLine, type SessionSandbox } from "../../lib/model/cloud-sandbox";
import { Button, Icon, Spinner, toastError } from "../primitives";
import { openSurface } from "../surfaces/open";

/** Characters of the command the line shows; the middle is cut. */
const COMMAND_CHARS = 44;

export function SandboxTray({ chatId, record, hostOnline = true }: { chatId: string; record: SessionSandbox; hostOnline?: boolean }) {
  const backend = useBackend();
  const full = sandboxLine(record);
  // The host asleep or offline: the line says what it last said, and nothing spins or stops.
  const line = hostOnline ? full : { ...full, busy: false, tone: full.tone === "running" ? ("muted" as const) : full.tone, stopRunId: undefined, since: undefined, message: full.message ?? "as last reported" };
  const [stopping, setStopping] = useState<string | undefined>(undefined);
  const held = heldLine(record);
  const open = () => openSurface("sandbox", { chatId });
  const stop = () => {
    const runId = line.stopRunId;
    if (runId === undefined) return;
    setStopping(runId);
    backend.sandbox
      .stopRun(chatId, runId)
      .catch(toastError)
      .finally(() => setStopping(undefined));
  };
  // What a screen reader hears when the state changes: never the ticking time.
  const spoken = [line.lead === "Sandbox" && line.command ? "Sandbox running" : line.lead, line.message].filter(Boolean).join(". ");

  return (
    <div className="cmp-tray cmp-sandbox" data-tone={line.tone}>
      <div className="cmp-sandbox-row">
        <button type="button" className="cmp-sandbox-open" onClick={open} aria-description="Open the sandbox">
          <span className="cmp-sandbox-glyph" aria-hidden="true">
            {line.busy ? <Spinner size={12} label="" /> : <Icon name={line.tone === "error" ? "danger-triangle" : "sandbox"} size={13} />}
          </span>
          <span className="cmp-sandbox-text">
            <span className="cmp-sandbox-lead">{line.lead}</span>
            {line.command !== undefined ? (
              <>
                <span className="cmp-sandbox-sep">·</span>
                <span className="cmp-sandbox-word">running</span>
                <code className="cmp-sandbox-cmd" title={line.command}>
                  {middleTruncate(line.command, COMMAND_CHARS)}
                </code>
              </>
            ) : null}
            {line.size !== undefined ? <span className="cmp-sandbox-meta cmp-sandbox-size">· {line.size}</span> : null}
            {line.since !== undefined ? <Elapsed since={line.since} /> : null}
            {line.background !== undefined ? (
              <span className="cmp-sandbox-meta">
                · {line.background.replace(/ in background$/, "")}
                <span className="cmp-sandbox-bg-word"> in background</span>
              </span>
            ) : null}
            {line.message !== undefined ? (
              <span className="cmp-sandbox-message" title={line.message}>
                · {line.message}
              </span>
            ) : null}
          </span>
        </button>
        {line.stopRunId !== undefined ? (
          <Button size="sm" variant="ghost" icon="stop" className="cmp-sandbox-stop" disabled={stopping === line.stopRunId} onClick={stop} aria-label="Stop the run in the sandbox">
            {stopping === line.stopRunId ? "Stopping…" : "Stop"}
          </Button>
        ) : null}
      </div>
      {held ? (
        <div className="cmp-sandbox-row cmp-sandbox-held">
          <span className="cmp-sandbox-glyph" aria-hidden="true">
            <Icon name="document" size={13} />
          </span>
          <span className="cmp-sandbox-text cmp-sandbox-held-text">
            <span className="cmp-sandbox-lead">{held.text}</span>
            {held.reason ? (
              <span className="cmp-sandbox-message" title={held.reason}>
                · {held.reason}
              </span>
            ) : null}
          </span>
          <Button size="sm" variant="ghost" className="cmp-sandbox-stop" onClick={() => openSurface("sandbox", { chatId, params: { focus: "held", ...(held.sandbox !== undefined ? { sandbox: held.sandbox } : {}) } })} aria-label={`Review: ${held.text}${held.reason ? `. ${held.reason}` : ""}`}>
            Review
          </Button>
        </div>
      ) : null}
      <span className="visually-hidden" aria-live="polite">
        {spoken}
      </span>
    </div>
  );
}

/** "· 4 min", ticking once a second while it runs. */
function Elapsed({ since }: { since: number }) {
  const now = useNow(1_000);
  return <span className="cmp-sandbox-meta cmp-sandbox-time" aria-hidden="true">· {durationText(now - since)}</span>;
}
