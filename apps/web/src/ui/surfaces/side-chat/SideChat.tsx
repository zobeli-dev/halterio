// The side chat surface. Three faces (logic.ts `SideChatParams`):
//   - opened from the launcher, or `fork`: the session is forked into a side chat (the
//     desktop's surface picker, side_chats.rs `create_side_chat`), and the tab then shows it;
//   - `list`: the session's side chats and subagents (the desktop's lanes card), with Fork
//     session and a composer whose first message starts an empty side chat on the parent's
//     computer, in its checkout, with its agent and model (logic.ts `sideChatTarget`);
//   - a `chatId`: that side chat, with the session's own transcript and composer
//     (questions, queue, Stop), made to fit the pane.
//
// The one place outside src/ui/composer and the shell that mounts the transcript and the
// composer (apps/web/README.md, "Import rule").

import { useCallback, useEffect, useId, useRef, useState } from "react";
import { useBackend, useNow, useSessionView, useSimpleInterface, useWorkspace } from "../../../app/hooks";
import { navigate } from "../../../app/router";
import type { Backend, ImageUpload, NewSessionStep } from "../../../lib/backend/backend";
import type { ChatConfig, ChatIndicator } from "../../../lib/model/types";
import { subagentSpawns, type SubagentSpawn } from "../../../lib/model/subagents";
import { formatTimeAgo } from "../../../lib/model/view";
import { useStore } from "../../../lib/store";
// The side chat runs the session's own transcript and composer (README, "Import rule").
import { Composer, DEFAULT_CONFIG, DraftComposer, rememberSessionAccess } from "../../composer/Composer";
import { AgentMark, Button, EmptyState, ErrorBoundary, Icon, IconButton, Spinner, Wings, toastError } from "../../primitives";
import { Transcript } from "../../transcript/Transcript";
import { openSurface } from "../open";
import type { SurfaceProps } from "../types";
import { NEW_SIDE_CHAT, forkMayHaveLanded, placeLine, runningSideChats, sideChatConfig, sideChatRows, sideChatTarget, sideChatTitle, startBlocked, startFailure, statusPill, type SideChatParams, type SideChatRow } from "./logic";
import { cutOffs, listFailures } from "./failures";
import "./side-chat.css";

const PROGRESS: Record<NewSessionStep, string> = {
  computer: "Waking the Cloud computer…",
  clone: "Cloning the project…",
  agent: "Starting the side chat…",
};

/** Focus belongs in the pane: it was opened from the pane itself (its launcher or a tab), not restored on load. */
function focusInPane(): boolean {
  return document.activeElement?.closest(".rp") != null;
}

export default function SideChat({ context, params, tab, setParams, close }: SurfaceProps<SideChatParams>) {
  const [focus] = useState(focusInPane);
  const created = useRef(false);
  // Just opened: fork, with an id minted now and kept in the tab (logic.ts `SideChatParams`).
  const [minted] = useState(() => crypto.randomUUID());
  const fresh = params.chatId === undefined && params.fork === undefined && params.list !== true;
  useEffect(() => {
    if (fresh) setParams({ fork: minted });
  }, [fresh, minted, setParams]);
  if (context.kind !== "session") return null;
  const parentId = context.chatId;
  const showAll = () => openSurface("sideChat", { chatId: parentId, params: { list: true } });
  if (params.chatId !== undefined) {
    return <SideChatView chatId={params.chatId} active={tab.active} autoFocus={created.current} onShowAll={showAll} close={close} />;
  }
  if (params.list !== true) {
    return (
      <Forking
        parentId={parentId}
        forkId={params.fork}
        onDone={(chatId) => {
          created.current = focus;
          setParams({ chatId, fork: undefined });
        }}
        onFailed={(message) => {
          // A definite refusal: the session's list says why. Open (or focus) its one list
          // tab, then close this one, so failed forks never pile up list tabs.
          listFailures.set(parentId, message);
          openSurface("sideChat", { chatId: parentId, params: { list: true } });
          close();
        }}
        onClose={close}
      />
    );
  }
  return (
    <SideChatHome
      parentId={parentId}
      autoFocus={focus}
      onCreated={(chatId) => {
        created.current = true;
        setParams({ chatId, list: undefined });
      }}
      onOpen={(chatId) => {
        // Its own tab: focused if one already shows it.
        openSurface("sideChat", { chatId: parentId, params: { chatId } });
      }}
    />
  );
}

// ───────────────────────────── forking ─────────────────────────────

/** One request per fork id, however often the tab mounts (StrictMode, keepMounted). */
const forks = new Map<string, Promise<{ chatId: string }>>();

function forkOnce(backend: Backend, parentId: string, chatId: string): Promise<{ chatId: string }> {
  let pending = forks.get(chatId);
  if (!pending) {
    pending = backend.sideChat.fork({ sourceChatId: parentId, parentChatId: parentId, chatId });
    forks.set(chatId, pending);
    const forget = () => forks.delete(chatId);
    pending.then(forget, forget);
  }
  return pending;
}

interface ForkingProps {
  parentId: string;
  forkId: string | undefined;
  onDone: (chatId: string) => void;
  /** A definite refusal: the id is dropped. */
  onFailed: (message: string) => void;
  onClose: () => void;
}

function Forking({ parentId, forkId, onDone, onFailed, onClose }: ForkingProps) {
  const backend = useBackend();
  const done = useRef(onDone);
  const failed = useRef(onFailed);
  done.current = onDone;
  failed.current = onFailed;
  // Cut off on the way (logic.ts `forkMayHaveLanded`): the tab keeps its id and says why.
  const cutOff = useStore(cutOffs.store, (all) => (forkId === undefined ? undefined : all.get(forkId)));
  const [attempt, setAttempt] = useState(0);
  // The copy was made after all: its row reached the workspace.
  const landed = useWorkspace((ws) => forkId !== undefined && ws.byId.has(forkId));
  useEffect(() => {
    if (cutOff !== undefined && landed && forkId !== undefined) done.current(forkId);
  }, [cutOff, landed, forkId]);
  useEffect(() => {
    if (forkId === undefined) return;
    let live = true;
    // Asking (again): no longer cut off.
    cutOffs.set(forkId, undefined);
    forkOnce(backend, parentId, forkId).then(
      (made) => {
        if (live) done.current(made.chatId);
      },
      (error: unknown) => {
        if (!live) return;
        if (forkMayHaveLanded(error)) cutOffs.set(forkId, startFailure(error));
        else failed.current(startFailure(error));
      },
    );
    return () => {
      live = false;
    };
  }, [backend, parentId, forkId, attempt]);
  if (cutOff !== undefined) {
    return (
      <div className="rp-panel sc">
        <div className="rp-center">
          <EmptyState
            title="The side chat didn’t start"
            description={cutOff}
            action={
              <span className="sc-retry">
                <Button
                  size="sm"
                  variant="subtle"
                  onClick={() => {
                    // The same id: the engine hands back the copy if it made one.
                    setAttempt((n) => n + 1);
                  }}
                >
                  Try again
                </Button>
                <Button size="sm" variant="ghost" onClick={onClose}>
                  Close tab
                </Button>
              </span>
            }
          />
        </div>
      </div>
    );
  }
  return (
    <div className="rp-panel sc">
      <div className="rp-center sc-forking" role="status">
        <Spinner size={16} label="Starting the side chat" />
        <span>Starting the side chat…</span>
      </div>
    </div>
  );
}

// ───────────────────────────── one side chat ─────────────────────────────

function SideChatView({ chatId, active, autoFocus, onShowAll, close }: { chatId: string; active: boolean; autoFocus: boolean; onShowAll: () => void; close: () => void }) {
  const backend = useBackend();
  const view = useSessionView(chatId);
  const loaded = useWorkspace((ws) => ws.loaded);
  const simple = useSimpleInterface();
  // A side chat that was here and is gone (deleted) closes its tab, as on the desktop.
  const seen = useRef(false);
  if (view) seen.current = true;
  const gone = loaded && !view;
  useEffect(() => {
    if (gone && seen.current) close();
  }, [gone, close]);
  // Watching it finish clears its "Done", as the shell does for the open session.
  const unseen = view?.unseen ?? false;
  useEffect(() => {
    if (active && unseen) backend.markSeen(chatId);
  }, [backend, chatId, active, unseen]);

  if (!view) {
    return (
      <div className="rp-panel sc">
        {gone ? (
          <div className="rp-center">
            <EmptyState
              title="This side chat isn’t here"
              description="It may have been deleted, or it belongs to another workspace."
              action={
                <Button size="sm" variant="subtle" onClick={close}>
                  Close tab
                </Button>
              }
            />
          </div>
        ) : (
          <div className="rp-center">
            <Spinner size={16} label="Loading the side chat" />
          </div>
        )}
      </div>
    );
  }

  const title = sideChatTitle(view);
  const pill = statusPill(view.indicator);
  const openAsSession = () => navigate({ name: "session", chatId });
  if (simple) {
    // The simpler interface: the tab already names the side chat, so no second header;
    // its two actions float over the conversation's corner.
    return (
      <div className="rp-panel sc" data-tr-scope="" data-simple="">
        <div className="sc-actions">
          <IconButton icon="list" size={24} iconSize={14} label="All side chats" onClick={onShowAll} />
          <IconButton icon="arrow-up-right" size={24} iconSize={13} label="Open as session" onClick={openAsSession} />
        </div>
        <div className="sc-conversation">
          <ErrorBoundary what="this side chat" resetKey={chatId}>
            <Transcript chatId={chatId} label="Side chat transcript" />
          </ErrorBoundary>
          <ErrorBoundary what="the composer" resetKey={chatId} compact>
            <Composer chatId={chatId} autoFocus={autoFocus} />
          </ErrorBoundary>
        </div>
      </div>
    );
  }
  return (
    <div className="rp-panel sc" data-tr-scope="">
      <div className="sc-head">
        <IconButton icon="list" size={24} iconSize={14} label="All side chats" onClick={onShowAll} />
        <AgentMark agent={view.harness} size={13} />
        <span className="sc-head-title truncate" title={title}>
          {title}
        </span>
        {pill ? <StatusPill indicator={view.indicator} label={pill} /> : null}
        <span className="sc-spacer" />
        <IconButton icon="arrow-up-right" size={24} iconSize={13} label="Open as session" onClick={openAsSession} />
      </div>
      <div className="sc-conversation">
        <ErrorBoundary what="this side chat" resetKey={chatId}>
          <Transcript chatId={chatId} label="Side chat transcript" />
        </ErrorBoundary>
        <ErrorBoundary what="the composer" resetKey={chatId} compact>
          <Composer chatId={chatId} autoFocus={autoFocus} />
        </ErrorBoundary>
      </div>
    </div>
  );
}

// ───────────────────────────── the list, and a new side chat ─────────────────────────────

function sameRows(a: readonly SideChatRow[], b: readonly SideChatRow[]): boolean {
  return a.length === b.length && a.every((r, i) => r.view === b[i]?.view);
}

function sameSpawns(a: readonly SubagentSpawn[], b: readonly SubagentSpawn[]): boolean {
  return a.length === b.length && a.every((s, i) => {
    const t = b[i];
    return t !== undefined && s.ref === t.ref && s.status === t.status && s.title === t.title && s.tail === t.tail;
  });
}

const sameIds = (a: readonly string[], b: readonly string[]) => a.length === b.length && a.every((id, i) => id === b[i]);

interface SideChatHomeProps {
  parentId: string;
  autoFocus: boolean;
  onCreated: (chatId: string) => void;
  onOpen: (chatId: string) => void;
}

function SideChatHome({ parentId, autoFocus, onCreated, onOpen }: SideChatHomeProps) {
  const backend = useBackend();
  const failure = useStore(listFailures.store, (all) => all.get(parentId));
  const setFailure = useCallback((next: string | undefined) => listFailures.set(parentId, next), [parentId]);
  const ids = useId();
  const parent = useSessionView(parentId);
  const loaded = useWorkspace((ws) => ws.loaded);
  const rows = useWorkspace((ws) => sideChatRows(ws, parentId), sameRows);
  // Stop all covers side chats of side chats too (side_chat_attention.rs `stop_side_chats`).
  const running = useWorkspace((ws) => runningSideChats(ws, parentId), sameIds);
  const spawns = useStore(backend.session(parentId).transcript, (t) => subagentSpawns(t.entries), sameSpawns);
  const [picked, setPicked] = useState<ChatConfig | undefined>(undefined);
  const config = picked ?? sideChatConfig(parent?.chat, DEFAULT_CONFIG);
  const [progress, setProgress] = useState<string | undefined>(undefined);
  const blocked = progress ?? startBlocked(parent, loaded);

  const submit = useCallback(
    async ({ text, images }: { text: string; images?: ImageUpload[] }) => {
      if (!parent) throw new Error(startBlocked(parent, loaded));
      setFailure(undefined);
      setProgress(PROGRESS.agent);
      const chatId = crypto.randomUUID();
      try {
        await backend.createSession({
          prompt: text,
          images,
          config,
          target: sideChatTarget(parent.chat),
          parentChatId: parentId,
          chatId,
          onProgress: ({ step, done }) => {
            if (!done) setProgress(PROGRESS[step]);
          },
        });
        rememberSessionAccess(chatId, config);
        onCreated(chatId);
      } catch (e) {
        setFailure(startFailure(e));
        throw e;
      } finally {
        setProgress(undefined);
      }
    },
    [backend, parent, parentId, config, loaded, onCreated, setFailure],
  );

  const stopAll = () => {
    for (const id of running) backend.session(id).stop().catch(toastError);
  };
  const fork = () => {
    setFailure(undefined);
    openSurface("sideChat", { chatId: parentId, params: { fork: crypto.randomUUID() } });
  };

  return (
    <div className="rp-panel sc sc-home" data-tr-scope="">
      <div className="sc-home-scroll">
        <section className="sc-section" aria-labelledby={`${ids}-chats`}>
          <div className="sc-heading">
            <h2 id={`${ids}-chats`} className="sc-heading-label">
              Side chats
            </h2>
            {running.length > 0 ? (
              <button type="button" className="sc-stop-all" onClick={stopAll} aria-label={`Stop ${running.length} running side chat${running.length === 1 ? "" : "s"}`} title="Stop every running side chat">
                <Icon name="stop" size={11} />
                Stop all
              </button>
            ) : null}
            <IconButton icon="fork" size={22} iconSize={13} label="Fork session" disabled={blocked !== undefined} onClick={fork} />
          </div>
          {rows.length === 0 ? (
            <p className="sc-empty">
              {loaded ? "No side chats yet. Write below to start an empty one on the same computer and checkout, or fork the session to bring this conversation along." : "Loading…"}
            </p>
          ) : (
            <ul className="sc-list">
              {rows.map((row) => (
                <li key={row.view.id}>
                  <SideChatRowView row={row} onOpen={onOpen} />
                </li>
              ))}
            </ul>
          )}
        </section>
        {spawns.length > 0 ? (
          <section className="sc-section" aria-labelledby={`${ids}-subagents`}>
            <div className="sc-heading">
              <h2 id={`${ids}-subagents`} className="sc-heading-label">
                Subagents
              </h2>
            </div>
            <ul className="sc-list">
              {spawns.map((spawn) => (
                <li key={spawn.ref}>
                  <button type="button" className="sc-row" onClick={() => openSurface("subagent", { chatId: parentId, params: { chatId: parentId, ref: spawn.ref, title: spawn.title } })}>
                    <span className="sc-mark">
                      <SubagentMark status={spawn.status} />
                    </span>
                    <Icon name="bot" size={13} className="sc-row-agent" />
                    <span className="sc-row-text">
                      <span className="sc-row-title truncate">{spawn.title}</span>
                      {spawn.tail ? <span className="sc-row-sub truncate">{spawn.tail}</span> : null}
                    </span>
                    {spawn.status === "failed" ? <StatusPill indicator="errored" label="Failed" /> : null}
                  </button>
                </li>
              ))}
            </ul>
          </section>
        ) : null}
      </div>
      <div className="sc-new">
        <DraftComposer
          deviceId={parent?.deviceId}
          deviceName={parent?.deviceName}
          config={config}
          onConfigChange={setPicked}
          onSubmit={submit}
          blocked={blocked}
          placeholder={`${NEW_SIDE_CHAT}: ask something on the side…`}
          autoFocus={autoFocus}
          scope={{ chatId: parentId }}
          draftKey={`side:${parentId}`}
        />
        <div className="sc-new-line">
          {failure ? (
            <span className="sc-new-failure" role="alert">
              {failure}
              <button type="button" className="sc-new-dismiss" aria-label="Dismiss" onClick={() => setFailure(undefined)}>
                <Icon name="close" size={10} />
              </button>
            </span>
          ) : (
            <span className="truncate" role="status">
              {progress ?? placeLine(parent)}
            </span>
          )}
        </div>
      </div>
    </div>
  );
}

function SideChatRowView({ row, onOpen }: { row: SideChatRow; onOpen: (chatId: string) => void }) {
  const now = useNow(30_000);
  const { view } = row;
  const pill = statusPill(view.indicator);
  return (
    <button type="button" className="sc-row" aria-label={`Open side chat ${row.title}${pill ? `, ${pill}` : ""}`} onClick={() => onOpen(view.id)}>
      <span className="sc-mark">
        <StatusMark indicator={view.indicator} />
      </span>
      <AgentMark agent={view.harness} size={13} />
      <span className="sc-row-text">
        <span className="sc-row-title truncate">{row.title}</span>
        {row.branch ? (
          <span className="sc-row-sub truncate">
            <Icon name="git-branch" size={10} />
            {row.branch}
          </span>
        ) : null}
      </span>
      {pill ? <StatusPill indicator={view.indicator} label={pill} /> : <span className="sc-time">{formatTimeAgo(row.activity, now)}</span>}
    </button>
  );
}

/** Working spins, Completed wears the check, the rest a dot in the status color. */
function StatusMark({ indicator }: { indicator: ChatIndicator }) {
  if (indicator === "working") return <Wings label="Running" />;
  if (indicator === "completed") return <Icon name="check" size={12} className="sc-check" />;
  return <span className="sc-dot" data-status={indicator} aria-hidden="true" />;
}

function SubagentMark({ status }: { status: SubagentSpawn["status"] }) {
  if (status === "running") return <Wings label="Running" />;
  if (status === "done") return <Icon name="check" size={12} className="sc-check" />;
  return <span className="sc-dot" data-status="errored" aria-hidden="true" />;
}

function StatusPill({ indicator, label }: { indicator: ChatIndicator; label: string }) {
  return (
    <span className="sc-pill" data-status={indicator}>
      {label}
    </span>
  );
}
