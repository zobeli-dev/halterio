// The Sandbox surface: one session's Cloud sandbox, top to bottom: what it is and how long
// it has been awake (with Stop sandbox and Delete…), changes it holds back, its public ports, and its
// runs, newest first with the live ones on top. A run opens into its output: live through
// the host's stream, ended runs paged from the end.
//
// The record (synced, no call) draws the header at once. The runs come from the host
// (`CloudSandboxRuns`), asked again whenever the record changes. With the host offline it
// says so and shows the record's own runs; Stop and Delete then go to the edge, which
// works while the host sleeps.
//
// A deleted sandbox's record stays a day (§10.3): the surface then reads "Sandbox deleted"
// with the host's message and no Stop or Delete, and its runs stay readable while the host
// has them (their output went with the sandbox; the end the host kept still shows).
//
// A session whose agent added sandboxes by name gets a switcher at the top (the first reads
// "Sandbox", the others by name, each with its state dot). The rest is the selected one
// (the tab's `sandbox` param; absent: the session's first), and every call carries its name.

import { useCallback, useEffect, useLayoutEffect, useMemo, useRef, useState, type Ref, type UIEvent } from "react";
import { useBackend, useNow, useSessionView, useWorkspace } from "../../../app/hooks";
import { BackendError, type Backend } from "../../../lib/backend/backend";
import { SANDBOX_ACTION, type SandboxRun, type SandboxRuns } from "../../../lib/backend/apis/sandbox";
import { allSandboxes, findSandbox, heldText, heldWhy, outcomeSpoken, portsShown, runNotes, runOutcome, sandboxAwake, sandboxBusy, sandboxCount, sandboxLabel, sandboxRunning, sandboxStateLabel, type ChangedFile, type SandboxRunSummary, type SessionSandbox } from "../../../lib/model/cloud-sandbox";
import { Button, Dialog, EmptyState, Icon, IconButton, ScrollArea, Spinner, toast, toastError } from "../../primitives";
import type { SurfaceProps } from "../types";
import { changeLabel, runFacts, runRows, sandboxHeader, type RunRow } from "./logic";
import { OutputBuffer, ansiPieces } from "./output";
import "./sandbox.css";

/** Bytes per page of output. */
const PAGE = 64 * 1024;
/** One line of output, px: the window draws only what shows. */
const LINE = 18;
const OVERSCAN = 30;

type Runs = { status: "loading" } | { status: "ready"; data: SandboxRuns } | { status: "offline"; error: BackendError } | { status: "error"; error: BackendError };

export default function SandboxSurface({ context, params, setParams, close }: SurfaceProps) {
  if (context.kind !== "session") return null;
  const str = (v: unknown): string | undefined => (typeof v === "string" && v !== "" ? v : undefined);
  return (
    <SandboxPanel
      chatId={context.chatId}
      focus={str(params.focus)}
      focusRun={str(params.run)}
      selected={str(params.sandbox)}
      // Another sandbox: what the tab was asked to show of the last one doesn't apply.
      onSelect={(name) => setParams({ sandbox: name, focus: undefined, run: undefined })}
      close={close}
    />
  );
}

function SandboxPanel({ chatId, focus, focusRun, selected, onSelect, close }: { chatId: string; focus: string | undefined; focusRun: string | undefined; selected: string | undefined; onSelect: (name: string | undefined) => void; close: () => void }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const session = view?.sandbox;
  // The sandbox shown: the one selected, else (it went away, or none was) the record's top one.
  const record = session ? (findSandbox(session, selected) ?? findSandbox(session, session.name)) : undefined;
  const name = record?.name;
  const runs = useRuns(backend, chatId, name, record ? `${record.updatedAt}:${session?.updatedAt ?? 0}` : undefined);
  const hostName = useHostName(record?.hostDeviceId, view?.deviceName);
  const asleep = useWorkspace((ws) => (record ? ws.deviceById.get(record.hostDeviceId)?.presence === "asleep" : false));
  const offline = runs.status === "offline";
  const heldRef = useRef<HTMLElement>(null);
  useEffect(() => {
    if (focus === "held") heldRef.current?.scrollIntoView({ block: "nearest" });
  }, [focus, record?.heldPatch]);

  if (!record) {
    return (
      <div className="rp-panel">
        <div className="rp-center">
          {view ? <EmptyState compact title="This session has no sandbox" description="One is made the first time its agent runs something in a sandbox." /> : <Spinner label="Loading the sandbox" />}
        </div>
      </div>
    );
  }

  const fresh = runs.status === "ready" ? runs.data : undefined;
  const rows = runRows(fresh?.runs, record);
  return (
    <div className="rp-panel sbx">
      <ScrollArea className="rp-body" tabIndex={-1} role="region" aria-label="Sandbox">
        {session && sandboxCount(session) > 1 ? <Switcher session={session} shown={name} onSelect={onSelect} /> : null}
        {offline ? (
          <div className="rp-strip" role="status">
            <span className="rp-strip-text">
              {asleep
                ? `${hostName} is asleep. This is the sandbox as it last reported; its runs’ output shows when ${hostName} wakes.`
                : `${hostName} is offline. This is the sandbox as it last reported; its runs’ output shows when ${hostName} is back.`}
            </span>
          </div>
        ) : runs.status === "error" ? (
          <div className="rp-strip" role="alert">
            <span className="rp-strip-text">{runs.error.message}</span>
          </div>
        ) : null}
        <Header key={name ?? ""} chatId={chatId} record={record} hoursUsed={fresh?.hoursUsed} offline={offline} onGone={close} />
        {record.heldPatch && record.state !== "deleted" ? <Held key={name ?? ""} ref={heldRef} chatId={chatId} record={record} runs={fresh?.runs} offline={offline} /> : null}
        {/* Links work only while it is awake: a stop drops them at once, before the host's next write. */}
        {portsShown(record.state) && record.ports.length > 0 ? <Ports record={record} /> : null}
        <section className="sbx-section" aria-labelledby="sbx-runs">
          <h2 className="sbx-heading" id="sbx-runs">
            Runs
          </h2>
          {rows.length === 0 ? (
            runs.status === "loading" ? (
              <div className="sbx-quiet" role="status">
                <Spinner size={12} label="Loading runs" /> Loading runs…
              </div>
            ) : (
              <p className="sbx-quiet">Nothing has run here yet.</p>
            )
          ) : (
            <ul className="sbx-runs">
              {rows.map((row) => (
                <RunItem key={(row.full ?? row.summary).id} chatId={chatId} sandbox={name} row={row} focused={(row.full ?? row.summary).id === focusRun} nowCores={record.state === "deleted" ? undefined : record.cores} offline={offline} deleted={record.state === "deleted"} hostName={hostName} onChanged={runs.reload} />
              ))}
            </ul>
          )}
        </section>
      </ScrollArea>
    </div>
  );
}

/** The host's runs of one sandbox: asked when the surface shows and again whenever its record changes. */
function useRuns(backend: Backend, chatId: string, name: string | undefined, version: string | undefined): Runs & { reload: () => void } {
  const [state, setState] = useState<Runs>({ status: "loading" });
  const [nonce, setNonce] = useState(0);
  // Another sandbox: its runs aren't these.
  const [shownFor, setShownFor] = useState(name);
  if (shownFor !== name) {
    setShownFor(name);
    setState({ status: "loading" });
  }
  useEffect(() => {
    if (version === undefined) return;
    let live = true;
    backend.sandbox.runs(chatId, name).then(
      (data) => live && setState({ status: "ready", data }),
      (cause: unknown) => {
        if (!live) return;
        const error = cause instanceof BackendError ? cause : new BackendError("unknown", SANDBOX_ACTION.runs);
        const offline = error.code === "deviceOffline" || error.code === "noComputer" || error.code === "network" || error.code === "timeout";
        setState({ status: offline ? "offline" : "error", error });
      },
    );
    return () => {
      live = false;
    };
  }, [backend, chatId, name, version, nonce]);
  const reload = useCallback(() => setNonce((n) => n + 1), []);
  return { ...state, reload };
}

function useHostName(hostDeviceId: string | undefined, fallback: string | undefined): string {
  const name = useWorkspace((ws) => (hostDeviceId !== undefined ? ws.deviceById.get(hostDeviceId)?.name : undefined));
  return name ?? fallback ?? "The session’s computer";
}

// ───────────────────────────── switcher ─────────────────────────────

/** The dot of a sandbox's state: accent while at work, green when ready, red when it failed, faint asleep or deleted. */
const dotTone = (s: SessionSandbox): "running" | "ready" | "error" | "quiet" => (sandboxRunning(s) || sandboxBusy(s.state) ? "running" : s.state === "idle" ? "ready" : s.state === "error" ? "error" : "quiet");

/** The session's sandboxes, one compact button each: the first is "Sandbox", the others by name. */
function Switcher({ session, shown, onSelect }: { session: SessionSandbox; shown: string | undefined; onSelect: (name: string | undefined) => void }) {
  return (
    <div className="sbx-switch" role="group" aria-label="The session’s sandboxes">
      {allSandboxes(session).map((s) => {
        const label = s.name ?? "Sandbox";
        const on = s.name === shown;
        return (
          <button key={s.name ?? ""} type="button" className="sbx-switch-item" aria-pressed={on} aria-label={`${label}, ${sandboxStateLabel(s.state).replace(/…$/, "")}`} title={s.name !== undefined ? sandboxLabel(s.name) : undefined} onClick={() => (on ? undefined : onSelect(s.name))}>
            <span className="sbx-switch-dot" data-tone={dotTone(s)} aria-hidden="true" />
            <span className="sbx-switch-label">{label}</span>
          </button>
        );
      })}
      {(session.moreSandboxes ?? 0) > 0 ? <span className="sbx-switch-more">{session.moreSandboxes} more</span> : null}
    </div>
  );
}

// ───────────────────────────── header ─────────────────────────────

function Header({ chatId, record, hoursUsed, offline, onGone }: { chatId: string; record: SessionSandbox; hoursUsed: number | null | undefined; offline: boolean; onGone: () => void }) {
  const backend = useBackend();
  const head = sandboxHeader(record, hoursUsed);
  const [busy, setBusy] = useState<"stop" | "delete" | undefined>(undefined);
  const [confirming, setConfirming] = useState(false);
  const deleted = record.state === "deleted";
  const awake = sandboxAwake(record.state) && record.state !== "stopping";
  const sandboxId = record.sandboxId;
  const name = record.name;

  // With the host offline the edge stops and deletes it (it works while the host sleeps).
  const stop = () => {
    setBusy("stop");
    const work = offline && sandboxId !== undefined ? backend.sandbox.stop(sandboxId) : backend.sandbox.release(chatId, name !== undefined ? { sandbox: name } : {});
    work
      .then(() => toast("Sandbox stopped. It starts again when the agent runs something."))
      .catch(toastError)
      .finally(() => setBusy(undefined));
  };
  const remove = () => {
    setConfirming(false);
    setBusy("delete");
    const work = offline && sandboxId !== undefined ? backend.sandbox.remove(sandboxId).then(() => undefined) : backend.sandbox.release(chatId, { delete: true, ...(name !== undefined ? { sandbox: name } : {}) });
    work.then(
      (left) => {
        toast("Sandbox deleted");
        setBusy(undefined);
        // A host that keeps a record of it (§10.3) leaves this showing "Sandbox deleted";
        // an older one removes the record, and the tab has nothing left to show.
        if (left === null) onGone();
      },
      (e: unknown) => {
        toastError(e);
        setBusy(undefined);
      },
    );
  };

  return (
    <section className="sbx-head" aria-labelledby="sbx-state">
      <div className="sbx-head-top">
        <span className="sbx-tile" data-tone={offline ? undefined : record.state === "running" ? "running" : record.state === "error" ? "error" : undefined} aria-hidden="true">
          {sandboxBusy(record.state) && !offline ? <Spinner size={14} label="" /> : <Icon name={record.state === "error" ? "danger-triangle" : "sandbox"} size={16} />}
        </span>
        <div className="sbx-head-text">
          <h2 className="sbx-state" id="sbx-state" aria-live="polite">
            {/* A named one says its name before its state. */}
            {name !== undefined ? <span className="sbx-name">{sandboxLabel(name)} · </span> : null}
            {head.state}
            {head.size ? <span className="sbx-size"> · {head.size}</span> : null}
            {offline && !deleted ? <span className="sbx-size"> · as last reported</span> : null}
          </h2>
          {head.awake ? <p className="sbx-facts">{head.awake}</p> : null}
        </div>
        <div className="sbx-actions" hidden={deleted}>
          {awake ? (
            <Button size="sm" variant="subtle" disabled={busy !== undefined || (offline && sandboxId === undefined)} onClick={stop}>
              {busy === "stop" ? "Stopping…" : "Stop sandbox"}
            </Button>
          ) : null}
          {deleted ? null : (
            <Button size="sm" variant="ghost" className="sbx-quiet-danger" disabled={busy !== undefined || (offline && sandboxId === undefined)} onClick={() => setConfirming(true)} aria-label={busy === "delete" ? undefined : "Delete sandbox…"}>
              {busy === "delete" ? "Deleting…" : "Delete…"}
            </Button>
          )}
        </div>
      </div>
      {record.message ? (
        <p className={record.state === "error" ? "sbx-error" : "sbx-message"} role={record.state === "error" ? "alert" : undefined}>
          {record.message}
        </p>
      ) : null}
      {deleted ? (
        record.message ? null : <p className="sbx-explain">The next time the agent runs something in a sandbox, it gets a new one.</p>
      ) : (
        <p className="sbx-explain">A separate machine this session’s agent uses to build and test. It stops by itself when idle.</p>
      )}
      <Dialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title="Delete this sandbox?"
        actions={
          <>
            <Button onClick={() => setConfirming(false)}>Cancel</Button>
            <Button variant="danger" onClick={remove}>
              Delete sandbox
            </Button>
          </>
        }
      >
        Its build caches are lost. The session’s files aren’t affected.
      </Dialog>
    </section>
  );
}

// ───────────────────────────── held changes ─────────────────────────────

const Held = ({ ref, chatId, record, runs, offline }: { ref: Ref<HTMLElement>; chatId: string; record: SessionSandbox; runs: readonly SandboxRun[] | undefined; offline: boolean }) => {
  const backend = useBackend();
  const held = record.heldPatch;
  const why = heldWhy(record, runs);
  const [busy, setBusy] = useState<"apply" | "drop" | undefined>(undefined);
  const [failure, setFailure] = useState<string | undefined>(undefined);
  const [confirming, setConfirming] = useState(false);
  if (!held) return null;
  const act = (action: "apply" | "drop") => {
    setConfirming(false);
    setBusy(action);
    setFailure(undefined);
    backend.sandbox
      .patch(chatId, action, record.name)
      .then(
        () => toast(action === "apply" ? "Changes applied to the session’s files" : "Changes dropped"),
        (e: unknown) => setFailure(e instanceof Error ? e.message : "Couldn’t apply the sandbox’s changes."),
      )
      .finally(() => setBusy(undefined));
  };
  return (
    <section ref={ref} className="sbx-section sbx-held" aria-labelledby="sbx-held">
      <h2 className="sbx-heading" id="sbx-held">
        {heldText(held)}
      </h2>
      {/* The host's own words; an older host gives none. */}
      <p className="sbx-note">{why.reason ?? "They weren’t put in the session’s files when the run ended."}</p>
      {why.safety ? <p className="sbx-note">Halterio won’t apply these. You can drop them.</p> : null}
      <FileList files={held.files} />
      {(held.moreFiles ?? 0) > 0 ? <p className="sbx-note">{held.moreFiles} more</p> : null}
      {failure ? (
        <p className="sbx-error" role="alert">
          {failure}
        </p>
      ) : null}
      <div className="sbx-row-actions">
        {/* Held for safety: Apply would refuse, so only Drop is offered (the reason says why). */}
        {why.safety ? null : (
          <Button size="sm" variant="subtle" disabled={busy !== undefined || offline} onClick={() => act("apply")} aria-label="Apply the changes to the session’s files">
            {busy === "apply" ? "Applying…" : "Apply"}
          </Button>
        )}
        <Button size="sm" variant={why.safety ? "subtle" : "ghost"} disabled={busy !== undefined || offline} onClick={() => setConfirming(true)} aria-label="Drop the changes">
          {busy === "drop" ? "Dropping…" : "Drop"}
        </Button>
      </div>
      <Dialog
        open={confirming}
        onClose={() => setConfirming(false)}
        title="Drop these changes?"
        actions={
          <>
            <Button onClick={() => setConfirming(false)}>Cancel</Button>
            <Button variant="danger" onClick={() => act("drop")}>
              Drop changes
            </Button>
          </>
        }
      >
        The session’s files stay as they are. What the run changed in the sandbox is lost.
      </Dialog>
    </section>
  );
};

function FileList({ files }: { files: readonly ChangedFile[] }) {
  return (
    <ul className="sbx-files">
      {files.map((f) => (
        <li key={f.path} className="sbx-file">
          <span className="sbx-file-path" title={f.path}>
            {f.path}
          </span>
          <span className="sbx-file-kind">
            {changeLabel(f.change)}
            {f.binary ? " · binary" : ""}
          </span>
        </li>
      ))}
    </ul>
  );
}

// ───────────────────────────── ports ─────────────────────────────

function Ports({ record }: { record: SessionSandbox }) {
  const copy = (url: string) => {
    navigator.clipboard.writeText(url).then(
      () => toast("Link copied"),
      () => toast("Couldn’t copy the link. Your browser blocked the clipboard.", { tone: "danger" }),
    );
  };
  return (
    <section className="sbx-section" aria-labelledby="sbx-ports">
      <h2 className="sbx-heading" id="sbx-ports">
        Ports
      </h2>
      <ul className="sbx-ports">
        {record.ports.map((p) => (
          <li key={p.port} className="sbx-port">
            <Icon name="globe" size={14} className="sbx-port-icon" />
            <span className="sbx-port-text">
              <span className="sbx-port-head">
                <span className="sbx-port-number">Port {p.port}</span>
                <span className="sbx-port-label">Public link</span>
              </span>
              <span className="sbx-port-url" title={p.url}>
                {p.url.replace(/^https?:\/\//, "")}
              </span>
            </span>
            <a className="btn btn-ghost btn-sm" href={p.url} target="_blank" rel="noopener noreferrer" aria-label={`Open port ${p.port} in a new tab`}>
              Open
            </a>
            <IconButton icon="copy" size={28} label={`Copy the link to port ${p.port}`} onClick={() => copy(p.url)} />
          </li>
        ))}
      </ul>
      <p className="sbx-note">Anyone with a link can open it while the sandbox is awake.</p>
    </section>
  );
}

// ───────────────────────────── runs ─────────────────────────────

function RunItem({ chatId, sandbox, row, focused, nowCores, offline, deleted, hostName, onChanged }: { chatId: string; sandbox: string | undefined; row: RunRow; focused: boolean; nowCores: number | undefined; offline: boolean; deleted: boolean; hostName: string; onChanged: () => void }) {
  const backend = useBackend();
  const run: SandboxRun | SandboxRunSummary = row.full ?? row.summary;
  const live = run.endedAt === undefined;
  const [open, setOpen] = useState((live && !run.background) || focused);
  const itemRef = useRef<HTMLLIElement>(null);
  // Opened from a transcript's card: this run, open and in view.
  useEffect(() => {
    if (!focused) return;
    setOpen(true);
    itemRef.current?.scrollIntoView({ block: "nearest" });
  }, [focused]);
  const [stopping, setStopping] = useState(false);
  const now = useNow(live ? 1_000 : 60_000);
  const outcome = runOutcome(run);
  const facts = runFacts(run, nowCores, now);
  const bodyId = `sbx-run-${run.id}`;
  const stop = () => {
    setStopping(true);
    backend.sandbox
      .stopRun(chatId, run.id, sandbox)
      .then(onChanged, toastError)
      .finally(() => setStopping(false));
  };
  return (
    <li ref={itemRef} className="sbx-run" data-open={open || undefined} data-live={live || undefined}>
      <div className="sbx-run-head">
        <button type="button" className="sbx-run-toggle" aria-expanded={open} aria-controls={open ? bodyId : undefined} onClick={() => setOpen(!open)}>
          <Icon name="alt-arrow-down" size={12} className="sbx-chevron" />
          <span className="sbx-run-main">
            <code className="sbx-run-cmd" title={run.command}>
              {run.command}
            </code>
            <span className="sbx-run-facts">
              <Status outcome={outcome} still={offline} />
              {facts.map((f) => (
                <span key={f} className="sbx-run-fact">
                  {f}
                </span>
              ))}
            </span>
          </span>
        </button>
        {live && !offline && !deleted ? (
          <Button size="sm" variant="ghost" icon="stop" disabled={stopping} onClick={stop} aria-label={`Stop ${run.command}`}>
            {stopping ? "Stopping…" : "Stop"}
          </Button>
        ) : null}
      </div>
      {open ? (
        <div className="sbx-run-body" id={bodyId}>
          {row.full ? (
            <>
              {row.full.changedFiles.length > 0 ? <FileList files={row.full.changedFiles} /> : null}
              <Notes run={row.full} />
              <RunOutput chatId={chatId} sandbox={sandbox} run={row.full} deleted={deleted} onEnded={onChanged} />
            </>
          ) : (
            <>
              <Notes run={row.summary} />
              <p className="sbx-quiet">{offline ? `Its output shows when this browser can reach ${hostName}.` : "Loading…"}</p>
            </>
          )}
        </div>
      ) : null}
    </li>
  );
}

/** Where its changes went when they weren't applied, files it made executable, leftovers it had stopped. */
function Notes({ run }: { run: SandboxRun | SandboxRunSummary }) {
  if (run.endedAt === undefined) return null;
  const notes = runNotes(run);
  if (notes.lines.length === 0 && notes.executables.length === 0) return null;
  return (
    <div className="sbx-notes">
      {notes.lines.map((line) => (
        <p key={line} className="sbx-note">
          {line}
        </p>
      ))}
      {notes.executables.length > 0 ? (
        <p className="sbx-note">
          Made executable:{" "}
          {notes.executables.map((path, i) => (
            <span key={path}>
              {i > 0 ? ", " : null}
              <code className="sbx-note-path">{path}</code>
            </span>
          ))}
        </p>
      ) : null}
    </div>
  );
}

function Status({ outcome, still }: { outcome: ReturnType<typeof runOutcome>; still?: boolean }) {
  const spoken = outcomeSpoken(outcome);
  // The host can't be asked: say what it last said, without a spinner that never ends.
  if (outcome.kind === "running" && still) {
    return (
      <span className="sbx-status" data-kind="last">
        Was running
      </span>
    );
  }
  if (outcome.kind === "running") {
    return (
      <span className="sbx-status" data-kind="running">
        <Spinner size={10} label="Running" />
        <span>Running</span>
      </span>
    );
  }
  return (
    <span className="sbx-status" data-kind={outcome.kind} aria-label={spoken}>
      {outcome.kind === "ok" || outcome.kind === "failed" ? <span className="sbx-exit">{outcome.label}</span> : outcome.label}
    </span>
  );
}

/**
 * A run's output: live through the host's stream (it follows the end until the person
 * scrolls up), or an ended run's last page, with earlier pages on request. Only the lines
 * that show are in the DOM.
 */
function RunOutput({ chatId, sandbox, run, deleted, onEnded }: { chatId: string; sandbox: string | undefined; run: SandboxRun; deleted: boolean; onEnded: () => void }) {
  const backend = useBackend();
  // An ended run starts from its last page (`fromEnd`: the page says where it starts); a
  // live one follows from the end it had when it opened.
  const buffer = useMemo(() => new OutputBuffer(run.endedAt === undefined ? Math.max(0, run.outputBytes - PAGE) : 0), [run.id]); // eslint-disable-line react-hooks/exhaustive-deps
  const [, setVersion] = useState(0);
  const [state, setState] = useState<"loading" | "ready" | "error">("loading");
  const [error, setError] = useState<string | undefined>(undefined);
  const [earlier, setEarlier] = useState(false);
  const live = run.endedAt === undefined;
  const bump = useCallback(() => setVersion((v) => v + 1), []);
  const endedRef = useRef(onEnded);
  endedRef.current = onEnded;

  useEffect(() => {
    if (live) {
      const sub = backend.sandbox.watchRun(chatId, run.id, () => buffer.end, {
        onOpen: () => setError(undefined),
        onOutput: (offset, data, nextOffset) => {
          if (buffer.append(offset, data, nextOffset)) bump();
          setState("ready");
        },
        onEnd: () => {
          setState("ready");
          endedRef.current();
        },
        onDown: (e, willRetry) => {
          setState((s) => (s === "loading" ? "error" : s));
          setError(willRetry ? `${e.message} It reconnects by itself.` : e.message);
        },
      }, sandbox);
      // A run with no output yet has nothing to send.
      const quiet = setTimeout(() => setState((s) => (s === "loading" ? "ready" : s)), 1_500);
      return () => {
        clearTimeout(quiet);
        sub.stop();
      };
    }
    let alive = true;
    if (run.outputBytes === 0 || buffer.count > 0) {
      setState("ready");
      return;
    }
    backend.sandbox.output(chatId, run.id, "end", PAGE, sandbox).then(
      (page) => {
        if (!alive || buffer.count > 0) return;
        buffer.startAt(page.offset);
        buffer.append(page.offset, page.data, page.nextOffset);
        bump();
        setState("ready");
      },
      (e: unknown) => {
        if (!alive) return;
        // A deleted sandbox's logs are gone: the end the host kept is what there is.
        if (deleted) return setState("ready");
        setError(e instanceof Error ? e.message : "Couldn’t load the run’s output.");
        setState("error");
      },
    );
    return () => {
      alive = false;
    };
  }, [backend, chatId, sandbox, run.id, live, buffer, bump, run.outputBytes, deleted]);

  const loadEarlier = () => {
    const from = Math.max(0, buffer.start - PAGE);
    setEarlier(true);
    backend.sandbox
      .output(chatId, run.id, from, buffer.start - from, sandbox)
      .then((page) => {
        if (buffer.prepend(page.offset, page.data)) bump();
      }, toastError)
      .finally(() => setEarlier(false));
  };

  if (state === "loading") {
    return (
      <div className="sbx-out-note" role="status">
        <Spinner size={12} label="Loading output" /> Loading output…
      </div>
    );
  }
  if (state === "error" && buffer.count === 0) {
    return (
      <p className="sbx-error" role="alert">
        {error}
      </p>
    );
  }
  if (buffer.count === 0 && !live) {
    // The sandbox (and with it the run's log) was deleted: the end the host kept, if any.
    if (deleted && run.tail !== "") return <KeptTail run={run} />;
    return <div className="sbx-out-note">{deleted && run.outputBytes > 0 ? "Its output was deleted with the sandbox." : "No output."}</div>;
  }
  return (
    <>
      {error ? (
        <p className="sbx-message" role="status">
          {error}
        </p>
      ) : null}
      {buffer.hasEarlier ? (
        <button type="button" className="sbx-more" disabled={earlier} onClick={loadEarlier}>
          {earlier ? "Loading earlier output…" : "Load earlier output"}
        </button>
      ) : null}
      <OutputWindow buffer={buffer} live={live} label={`Output of ${run.command}`} />
    </>
  );
}

/** The end of a deleted sandbox's run, as the host kept it in the run's record. */
function KeptTail({ run }: { run: SandboxRun }) {
  const buffer = useMemo(() => {
    const b = new OutputBuffer(Math.max(0, run.outputBytes - new TextEncoder().encode(run.tail).length));
    b.append(b.start, run.tail);
    return b;
  }, [run.tail, run.outputBytes]);
  return (
    <>
      <p className="sbx-message">Its output was deleted with the sandbox. This is the end the host kept.</p>
      <OutputWindow buffer={buffer} live={false} label={`End of the output of ${run.command}`} />
    </>
  );
}

/** The lines that show, and the scroll that follows the end. */
function OutputWindow({ buffer, live, label }: { buffer: OutputBuffer; live: boolean; label: string }) {
  const box = useRef<HTMLDivElement>(null);
  const [top, setTop] = useState(0);
  const [height, setHeight] = useState(320);
  const [following, setFollowing] = useState(true);
  const count = buffer.count;
  const version = buffer.version;
  const prevStart = useRef(buffer.start);
  const prevCount = useRef(count);

  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    setHeight(el.clientHeight);
    const ro = typeof ResizeObserver !== "undefined" ? new ResizeObserver(() => setHeight(el.clientHeight)) : undefined;
    ro?.observe(el);
    return () => ro?.disconnect();
  }, []);

  // Follow the end; earlier output added above keeps what the person is reading in place.
  useLayoutEffect(() => {
    const el = box.current;
    if (!el) return;
    if (buffer.start < prevStart.current) {
      el.scrollTop += (count - prevCount.current) * LINE;
    } else if (following) {
      el.scrollTop = el.scrollHeight;
    }
    prevStart.current = buffer.start;
    prevCount.current = count;
    setTop(el.scrollTop);
  }, [version, count, following, buffer.start]);

  const onScroll = (e: UIEvent<HTMLDivElement>) => {
    const el = e.currentTarget;
    setTop(el.scrollTop);
    const atEnd = el.scrollTop + el.clientHeight >= el.scrollHeight - LINE;
    if (atEnd !== following) setFollowing(atEnd);
  };
  const jump = () => {
    setFollowing(true);
    const el = box.current;
    if (el) el.scrollTop = el.scrollHeight;
  };

  const first = Math.max(0, Math.floor(top / LINE) - OVERSCAN);
  const last = Math.min(count, Math.ceil((top + height) / LINE) + OVERSCAN);
  const lines = buffer.lines.slice(first, last);
  return (
    <div className="sbx-out-wrap">
      <div ref={box} className="sbx-out" tabIndex={0} role="region" aria-label={label} onScroll={onScroll}>
        <div className="sbx-out-space" style={{ height: count * LINE }}>
          <div className="sbx-out-lines" style={{ transform: `translateY(${first * LINE}px)` }}>
            {lines.map((line, i) => (
              <div key={first + i} className="sbx-out-line">
                {line === "" ? "​" : ansiPieces(line).map((p, k) => (p.fg === undefined && !p.bold && !p.dim ? p.text : <span key={k} className={pieceClass(p)}>{p.text}</span>))}
              </div>
            ))}
          </div>
        </div>
      </div>
      {!following && count > 0 ? (
        <button type="button" className="sbx-jump" onClick={jump}>
          <Icon name="arrow-down" size={12} /> Jump to end
        </button>
      ) : null}
    </div>
  );
}

const pieceClass = (p: { fg?: number; bold?: boolean; dim?: boolean }): string => [p.fg !== undefined ? `sbx-fg-${p.fg}` : "", p.bold ? "sbx-b" : "", p.dim ? "sbx-dim" : ""].filter(Boolean).join(" ");
