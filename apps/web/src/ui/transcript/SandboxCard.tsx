// The command card of an agent's `sandbox_run` (docs/design/cloud-sandboxes.md §10.6),
// drawn like a command row with a small "Sandbox" label. The synced transcript keeps the
// call's command and never its output, so the outcome is the record's run that the call
// matches (`matchSandboxRuns`), and opening the card asks the session's host for the
// output's end, following a run that still goes. A call with `sandbox` ran in that one of
// the session's sandboxes: the card says its name and opens it.

import { memo, useEffect, useId, useMemo, useState } from "react";
import { coresText, durationText, outcomeSpoken, runChangesText, runDuration, runNotes, runOutcome, sandboxRunInput, type SandboxRunSummary } from "../../lib/model/cloud-sandbox";
import { stripAnsi } from "../../lib/model/ansi";
import type { ToolPart } from "../../lib/model/types";
import type { SandboxRun } from "../../lib/backend/apis/sandbox";
import { useNow, useWorkspace } from "../../app/hooks";
import { Icon, Spinner } from "../primitives";
import { openSurface } from "../surfaces/open";
import { useTr } from "./shared";

/** Lines of output the card shows (as the command card's own output). */
const TAIL_LINES = 24;
/** Bytes of a live run's output the card follows from. */
const TAIL_BYTES = 16 * 1024;

export const SandboxCard = memo(function SandboxCard({ tool, run, hasRecord }: { tool: ToolPart; run: SandboxRunSummary | undefined; hasRecord: boolean }) {
  const input = sandboxRunInput(tool.call);
  const [open, setOpen] = useState(false);
  const bodyId = useId();
  const { chatId } = useTr();
  // The session's computer asleep or offline: the run is as it last reported, and nothing spins.
  const reachable = useWorkspace((ws) => {
    const presence = ws.byId.get(chatId)?.devicePresence;
    return presence === undefined || presence === "online" || presence === "unknown";
  });
  const live = run !== undefined && run.endedAt === undefined;
  const now = useNow(live && reachable ? 1_000 : 60_000);
  if (!input) return null;
  const outcome = run ? runOutcome(run) : undefined;
  const neverRan = !run && tool.isError;
  const size = coresText(run?.cores ?? input.needs?.cores);
  const name = input.sandbox;
  // The sandbox it ran in (`""`: the session's first, whichever the tab showed), at the run.
  const openSandbox = () => openSurface("sandbox", { chatId, params: { sandbox: name ?? "", ...(run ? { run: run.id } : {}) } });
  const content = (
    <>
      <Icon name="terminal" size={16} className="tr-tool-icon" />
      <span className="tr-tool-label">{name !== undefined ? `Sandbox ${name}` : "Sandbox"}</span>
      <span className="tr-tool-detail truncate">{input.command}</span>
      {size !== undefined && !neverRan ? <span className="tr-sbx-size">{size}</span> : null}
      {neverRan ? (
        <span className="tr-tool-failed">Couldn’t run in a sandbox</span>
      ) : outcome && outcome.kind !== "running" ? (
        <>
          <span className="tr-sbx-time">{durationText(runDuration(run as SandboxRunSummary, now))}</span>
          <span className="tr-sbx-status" data-kind={outcome.kind} aria-label={outcomeSpoken(outcome)}>
            {outcome.label}
          </span>
        </>
      ) : live && !reachable ? (
        <span className="tr-sbx-time">Was running</span>
      ) : live || !tool.resolved ? (
        <>
          {run ? <span className="tr-sbx-time">{run.background ? "In the background · " : ""}{durationText(runDuration(run, now))}</span> : null}
          <Spinner size={11} label="Running" />
        </>
      ) : null}
    </>
  );
  return (
    <li className="tr-tool tr-sbx" data-error={neverRan || undefined} data-open={open || undefined} data-file="">
      <div className="tr-tool-card">
        <button type="button" className="tr-tool-row" aria-expanded={open} aria-controls={open ? bodyId : undefined} onClick={() => setOpen(!open)}>
          {content}
        </button>
        <button type="button" className="tr-tool-open" aria-label={name !== undefined ? `Open sandbox ${name}` : "Open the sandbox"} title={name !== undefined ? `Open sandbox ${name}` : "Open the sandbox"} data-nocopy="" disabled={!hasRecord} onClick={openSandbox}>
          <Icon name="sandbox" size={13} />
        </button>
        {open ? (
          <div className="tr-tool-body" id={bodyId}>
            <pre className="tr-inv">
              <span className="tr-inv-prompt" data-nocopy="">
                ${" "}
              </span>
              {input.command}
              {input.cwd ? <span className="tr-inv-prompt">{`\nin ${input.cwd}`}</span> : null}
            </pre>
            {run ? <RunEnd chatId={chatId} sandbox={name} run={run} onOpen={openSandbox} /> : <div className="tr-tool-note">{neverRan ? "It never started: the sandbox couldn’t be had for it. The agent’s reply says why." : hasRecord ? "This run isn’t among the sandbox’s last ten." : "This session’s sandbox is gone."}</div>}
          </div>
        ) : null}
      </div>
    </li>
  );
});

/** The run's facts, changed files and the end of its output, from the host. */
function RunEnd({ chatId, sandbox, run, onOpen }: { chatId: string; sandbox: string | undefined; run: SandboxRunSummary; onOpen: () => void }) {
  const { backend } = useTr();
  const [full, setFull] = useState<SandboxRun | undefined>(undefined);
  const [error, setError] = useState<string | undefined>(undefined);
  const [text, setText] = useState("");
  const live = run.endedAt === undefined;

  useEffect(() => {
    let alive = true;
    backend.sandbox.runs(chatId, sandbox).then(
      (reply) => {
        if (!alive) return;
        const found = reply.runs.find((r) => r.id === run.id);
        setFull(found);
        if (found) setText(found.tail);
      },
      (e: unknown) => alive && setError(e instanceof Error ? e.message : "Couldn’t load the run’s output."),
    );
    return () => {
      alive = false;
    };
  }, [backend, chatId, sandbox, run.id, run.endedAt]);

  // A run that still goes: follow its end.
  useEffect(() => {
    if (!live || !full) return;
    let end = Math.max(0, full.outputBytes - TAIL_BYTES);
    const encoder = new TextEncoder();
    let acc = "";
    const sub = backend.sandbox.watchRun(chatId, run.id, () => end, {
      onOutput: (offset, data, nextOffset) => {
        // The host's own count when it gives one; the text is lossy UTF-8.
        const next = nextOffset ?? offset + encoder.encode(data).length;
        if (next <= end) return;
        acc = (acc + data).slice(-TAIL_BYTES);
        end = next;
        setText(acc);
      },
      onEnd: () => undefined,
    }, sandbox);
    return () => sub.stop();
  }, [backend, chatId, sandbox, run.id, live, full]);

  const lines = useMemo(() => {
    const all = stripAnsi(text).replace(/\n$/, "").split("\n");
    return { shown: all.slice(-TAIL_LINES).join("\n"), hidden: Math.max(0, all.length - TAIL_LINES) };
  }, [text]);
  const changes = runChangesText(run);
  // Why its changes weren't applied or brought back, what it made executable, leftovers stopped.
  const notes = run.endedAt === undefined ? undefined : runNotes({ ...run, ...(full ? { executables: full.executables, stoppedLeftovers: full.stoppedLeftovers, ...(full.heldReason !== undefined ? { heldReason: full.heldReason } : {}) } : {}) });
  return (
    <>
      {changes || full?.changedFiles.length ? (
        <div className="tr-tool-note">
          {changes ?? ""}
          {full && full.changedFiles.length > 0 ? (
            <ul className="tr-sbx-files">
              {full.changedFiles.map((f) => (
                <li key={f.path}>{f.path}</li>
              ))}
            </ul>
          ) : null}
        </div>
      ) : null}
      {notes && (notes.lines.length > 0 || notes.executables.length > 0) ? (
        <div className="tr-tool-note tr-sbx-notes">
          {notes.lines.map((line) => (
            <p key={line}>{line}</p>
          ))}
          {notes.executables.length > 0 ? (
            <p>
              Made executable:{" "}
              {notes.executables.map((path, i) => (
                <span key={path}>
                  {i > 0 ? ", " : null}
                  <code>{path}</code>
                </span>
              ))}
            </p>
          ) : null}
        </div>
      ) : null}
      {error ? (
        <div className="tr-tool-note" role="alert">
          {error}
        </div>
      ) : full === undefined ? (
        <div className="tr-tool-note">Loading output…</div>
      ) : lines.shown !== "" ? (
        <div className="tr-output">
          <pre>{lines.shown}</pre>
          <button type="button" className="tr-more" onClick={onOpen} data-nocopy="">
            {lines.hidden > 0 ? "Show all output in the sandbox" : "Open the sandbox"}
          </button>
        </div>
      ) : (
        <div className="tr-tool-note">{live ? "No output yet." : "No output."}</div>
      )}
    </>
  );
}
