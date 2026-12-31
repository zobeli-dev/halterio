// A bug's Overview (docs/design/hive.md §6; crates/ui/src/shell/hive/overview.rs): who it
// is (its purpose, where it lives, paused or not), what needs you (its digest's lines, with
// answers to tap, then its crew that wait), its crew, what its crew finished (Done), and the
// hive's mind (its files). The crew is read from the sessions the app already knows; the
// files are on the bug's host and come over `HiveFiles`, read again every few seconds while
// the surface shows. A file card opens the file in the pane, with the way back.
//
// The order: Who · Needs you · Outcome · Conversations · Crew · Done · Schedule · Hive’s mind ·
// Settings. A later block goes in its own file here and gets one line in `OverviewBody`.

import { useMemo, useRef, useState, useEffect } from "react";
import { useBackend, useWorkspace } from "../../../app/hooks";
import { cardNote, fileLabel, fileLines, shownText } from "../../../lib/model/hive";
import { cardLinesFor, cardNoteFor } from "../../../lib/model/hive-tidy";
import { formatTimeAgo } from "../../../lib/model/view";
import { userError } from "../../../lib/backend/backend";
import { useStore } from "../../../lib/store";
import { Icon, Menu, ScrollArea, Spinner, type MenuItem } from "../../primitives";
import { crewMenuItems, openBeside, threadMenuItems } from "../../hive/crewMenu";
import { bugThreads, threadTitle } from "../../../lib/model/hive-threads";
import { navigate } from "../../../app/router";
import { setDrawerOpen } from "../../../app/layout";
import { ConversationsBlock } from "./ConversationsBlock";
import { bugName, crewConversation, crewRow, crewUnion, doneOf, type CrewRow } from "../../hive/logic";
import { bugNeeds } from "../../hive/bugNeeds";
import { NeedsYou } from "../../hive/NeedsYou";
import { OutcomeBlock, useBugOutcome } from "../../hive/outcome/OutcomeBlock";
import { hostLine } from "../../hive/where";
import type { SurfaceProps } from "../types";
import { CrewLine } from "./CrewLine";
import { DoneBlock } from "./DoneBlock";
import { EditButton, FileEditor, useDraft } from "./FileEditor";
import { ScheduleBlock } from "./ScheduleBlock";
import { SettingsBlock } from "./SettingsBlock";
import { editable } from "../../../lib/model/hive-edit";
import { place } from "../../hive/where";
import type { OverviewParams } from "./index";
import { PausedCard, Who } from "./Who";
import "./overview.css";

export default function OverviewSurface({ context, params, setParams }: SurfaceProps<OverviewParams>) {
  if (context.kind !== "session") return null;
  return params.file !== undefined ? (
    <FileView chatId={context.chatId} file={params.file} onBack={() => setParams({ file: undefined })} />
  ) : (
    <OverviewBody chatId={context.chatId} onOpenFile={(file) => setParams({ file })} />
  );
}

type MenuAt = { x: number; y: number; items: MenuItem[] };

function OverviewBody({ chatId, onOpenFile }: { chatId: string; onOpenFile: (name: string) => void }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const files = useStore(backend.hive.files(chatId));
  const [menu, setMenu] = useState<MenuAt | undefined>(undefined);
  const anchor = useRef<HTMLSpanElement>(null);
  const view = ws.byId.get(chatId);
  const bug = view?.bug;
  const listing = files.data;
  // H13: the crew of its conversations is its crew too.
  const crewViews = useMemo(() => crewUnion(ws, chatId), [ws, chatId]);
  const crew = useMemo(() => crewViews.map((s) => crewRow(s, ws.now)), [crewViews, ws.now]);
  const threads = useMemo(() => bugThreads(ws, chatId).map((t) => ({ chatId: t.id, title: threadTitle(t), status: t.indicator, age: formatTimeAgo(t.sortAt, ws.now) })), [ws, chatId]);
  const done = useMemo(() => doneOf(ws, chatId, listing?.files), [ws, chatId, listing]);
  // H20: its outcome, and what it asks as the first "Needs you" line.
  const { shown: hasOutcomes, outcome, loading: outcomeLoading } = useBugOutcome(chatId);
  const needs = useMemo(() => bugNeeds(ws, chatId, outcome), [ws, chatId, outcome]);
  if (!view || !bug) return null;

  const open = (crewId: string) => void openBeside(chatId, crewId);
  const openSession = (id: string) => {
    setDrawerOpen(false);
    navigate({ name: "session", chatId: id });
  };
  const crewMenu = (row: CrewRow, x: number, y: number) => setMenu({ x, y, items: crewMenuItems(chatId, row.chatId, row.status, backend) });
  const host = view.deviceName;

  return (
    <ScrollArea className="rp-body ov" tabIndex={-1} role="region" aria-label="Overview">
      <Who name={bugName(view)} bug={bug} crewCount={crew.length} host={hostLine(ws, view, crewViews)} />
      {bug.paused === true ? <PausedCard chatId={chatId} held={bug.held ?? 0} /> : null}

      <Heading label="Needs you" count={needs.needs.length} />
      <NeedsYou
        bugs={[needs]}
        onOpenCrew={(_bug, id) => open(id)}
        onOpenThread={openSession}
        crewRow={(_bug, row) => <CrewLine row={row} onOpen={() => open(row.chatId)} onMenu={(x, y) => crewMenu(row, x, y)} />}
      />

      {hasOutcomes && !outcomeLoading ? (
        <>
          {outcome ? <Heading label="Outcome" count={0} /> : null}
          <OutcomeBlock chatId={chatId} outcome={outcome} />
        </>
      ) : null}

      <ConversationsBlock rows={threads} onOpen={openSession} onMenu={(row, x, y) => setMenu({ x, y, items: threadMenuItems(row.chatId, row.status, backend) })} />

      <Heading label="Crew" count={crew.length} />
      {crew.length === 0 ? (
        <p className="ov-quiet">No crew yet: the sessions it starts show here</p>
      ) : (
        crew.map((c) => <CrewLine key={c.chatId} row={c} conversation={crewConversation(ws, c.chatId)} onOpen={() => open(c.chatId)} onMenu={(x, y) => crewMenu(c, x, y)} />)
      )}

      <DoneBlock rows={done} onOpen={open} />
      <ScheduleBlock chatId={chatId} name={bugName(view)} paused={bug.paused === true} />

      <Heading label="Hive’s mind" count={listing?.files.length ?? 0} />
      {listing && listing.files.length > 0 ? (
        <div className="ov-files">
          {listing.files.map((f) => {
            const { label, kind } = fileLabel(f.name);
            // H14: a tidied NOTES.md says so first. H17: a playbook says what it is.
            const lines = cardLinesFor(f, ws.now);
            const note = cardNoteFor(cardNote(kind, f.modifiedMs > 0 ? formatTimeAgo(f.modifiedMs, ws.now) : undefined), f, ws.now);
            return (
              <button key={f.name} type="button" className="ov-card" onClick={() => onOpenFile(f.name)} data-testid={`hive-file-${f.name}`}>
                <span className="ov-card-top">
                  <span className="ov-card-name truncate">{label}</span>
                  {note !== "" ? <span className="ov-card-kind">{note}</span> : null}
                </span>
                {lines.length === 0 ? <span className="ov-card-empty">Nothing in it yet</span> : lines.map((l, i) => <span key={i} className="ov-card-line truncate">{l}</span>)}
              </button>
            );
          })}
        </div>
      ) : files.status === "error" && files.error ? (
        <p className="ov-error" role="alert">
          {files.error.message}
        </p>
      ) : listing ? (
        <p className="ov-quiet">The hive’s mind fills in with its first message</p>
      ) : files.status === "idle" ? (
        <p className="ov-quiet">The hive’s mind is on {host}. It shows here when this browser can reach it.</p>
      ) : (
        <p className="ov-quiet" role="status">
          Reading the hive’s mind…
        </p>
      )}

      <SettingsBlock chatId={chatId} bug={bug} />
      <span ref={anchor} className="sb-menu-anchor" style={menu ? { left: menu.x, top: menu.y } : undefined} aria-hidden="true" />
      <Menu open={menu !== undefined} onClose={() => setMenu(undefined)} anchor={anchor} placement="bottom-start" offset={0} width={220} ariaLabel="Crew actions" items={menu?.items ?? []} />
    </ScrollArea>
  );
}

function Heading({ label, count }: { label: string; count: number }) {
  return (
    <h3 className="ov-heading">
      {label}
      {count > 0 ? <span className="ov-count">{count}</span> : null}
    </h3>
  );
}

/** One file, whole, with the way back. Headings are set apart; the rest of Markdown isn't drawn (hive.md §8). */
function FileView({ chatId, file, onBack }: { chatId: string; file: string; onBack: () => void }) {
  const backend = useBackend();
  const files = useStore(backend.hive.files(chatId));
  const written = files.data?.files.find((f) => f.name === file)?.modifiedMs;
  const [text, setText] = useState<{ status: "loading" } | { status: "ready"; text: string } | { status: "error"; message: string }>({ status: "loading" });
  useEffect(() => {
    let live = true;
    backend.hive.readFile(chatId, file).then(
      (t) => live && setText({ status: "ready", text: t }),
      (e: unknown) => live && setText((prev) => (prev.status === "ready" ? prev : { status: "error", message: userError("read the bug’s files", e).message })),
    );
    return () => {
      live = false;
    };
    // Read again when the host says the file changed.
  }, [backend, chatId, file, written]);
  const { label } = fileLabel(file);
  const ws = useWorkspace();
  const draft = useDraft(chatId, file);
  const view = ws.byId.get(chatId);
  const editDeps = {
    write: (content: string, base: string) => backend.hive.writeFile(chatId, file, content, base),
    show: (t: string) => setText({ status: "ready", text: t }),
    computer: view ? place(ws, view.deviceId) : "another computer",
    name: view ? bugName(view) : "The bug",
  };
  return (
    <ScrollArea className="rp-body ov ov-file" tabIndex={-1} role="region" aria-label={label}>
      <div className="ov-file-bar">
        <button type="button" className="ov-back" onClick={onBack}>
          <Icon name="alt-arrow-left" size={12} />
          Overview
        </button>
        <span className="ov-file-name truncate">{label}</span>
        {editable(file) && text.status === "ready" && !draft ? <EditButton chatId={chatId} file={file} text={text.text} /> : null}
      </div>
      {draft ? (
        <FileEditor chatId={chatId} file={file} deps={editDeps} read={() => backend.hive.readFile(chatId, file)} />
      ) : text.status === "loading" ? (
        <p className="ov-quiet" role="status">
          <Spinner size={11} label="Reading" /> Reading…
        </p>
      ) : text.status === "error" ? (
        <p className="ov-error" role="alert">
          {text.message}
        </p>
      ) : (
        <div className="ov-text">
          {fileLines(shownText(file, text.text)).map((l, i) =>
            l.heading ? (
              <div key={i} className="ov-text-heading">
                {l.text}
              </div>
            ) : (
              <div key={i} className="ov-text-line">
                {l.text}
              </div>
            ),
          )}
        </div>
      )}
    </ScrollArea>
  );
}
