// Composer: the pill with attach, the agent/model/effort picker and one button that is
// Send, Queue or Stop; the todo and queue trays and the notices above it; the question
// panel in its place; the 24px footer below. specs/theme-assets.md §3.4, §3.5 (Question).
//
// Two components are exported and their props are frozen for the other folders:
//   <Composer chatId>      a session's composer (used by the shell; the side chat surface
//                          also passes `autoFocus`)
//   <DraftComposer …>      the same pill with no session behind it (used by new-session)
//
// The pieces: Pill.tsx (text area, attachments, "/" and "@" popups), ModelPicker.tsx,
// QueueTray.tsx, TodoTray.tsx, QuestionPanel.tsx, and logic.ts for every pure rule.
// Not here: dictation, starred models, the plan-usage rings (no contract for them).

import { useCallback, useMemo, useState } from "react";
import { showsContextRing, useBackend, useNow, useSessionView, useSimpleInterface, useWorkspace } from "../../app/hooks";
import type { CatalogScope, ImageUpload, PendingSend, SessionActivity, SessionHandle } from "../../lib/backend/backend";
import { CAP, type ChatConfig, type SecretRequest, type TurnLimit } from "../../lib/model/types";
import { shallowEqual, useStore } from "../../lib/store";
import { Button, Icon, Tooltip } from "../primitives";
import { openSurface } from "../surfaces/open";
import { acceptsEdits, compactCount, contextRing, isChatConfig, latestTodo, limitCopy, rememberAcceptEdits, replyPlaceholder, withAutoApprove } from "./logic";
import { Pill, type PillSubmit } from "./Pill";
import { QuestionPanel } from "./QuestionPanel";
import { QueueTray } from "./QueueTray";
import { TodoTray } from "./TodoTray";
import { SandboxTray } from "./SandboxTray";
import { ContinuedTray } from "./ContinuedTray";
import { NothingToHand, handOff } from "../hive/handoff";
import { talksTo } from "../hive/logic";
import "./composer.css";

export const DEFAULT_CONFIG: ChatConfig = { harness: "claude-code", model: null, reasoning: null, modelOptions: {}, sandbox: "workspace-write" };

/** Where the last agent, model and effort chosen in this browser are kept, for the next new session. */
export const LAST_CONFIG_KEY = "halterio.new.config";

/** The last choice made in this browser, or the default. */
export function rememberedConfig(): ChatConfig {
  try {
    const parsed: unknown = JSON.parse(window.localStorage.getItem(LAST_CONFIG_KEY) ?? "null");
    if (isChatConfig(parsed)) return parsed;
  } catch {
    // Unreadable or blocked: the default.
  }
  return DEFAULT_CONFIG;
}

function rememberConfig(config: ChatConfig): void {
  try {
    window.localStorage.setItem(LAST_CONFIG_KEY, JSON.stringify(config));
  } catch {
    // Not kept; fine.
  }
}

function localStore(): Storage | undefined {
  try {
    return window.localStorage;
  } catch {
    return undefined;
  }
}

/** Carry the access a new session was started with into its composer (the chat row keeps the sandbox only). */
export function rememberSessionAccess(chatId: string, config: ChatConfig): void {
  rememberAcceptEdits(localStore(), chatId, config.sandbox === "workspace-write" && config.autoApprove === true);
}

const message = (e: unknown, fallback: string): string => (e instanceof Error && e.message !== "" ? e.message : fallback);

// ───────────────────────────── session composer ─────────────────────────────

export function Composer({ chatId, autoFocus }: { chatId: string; /** Focus the text area on mount. Default true. */ autoFocus?: boolean }) {
  const backend = useBackend();
  const handle = backend.session(chatId);
  const view = useSessionView(chatId);
  const question = useStore(handle.question);
  const activity = useStore(handle.activity);
  const queue = useStore(handle.queue);
  const host = useStore(
    handle.transcript,
    (t) => ({ usage: t.contextUsage, presence: t.hostPresence, waking: t.hostWaking, name: t.hostName, failed: t.pendingSends.filter((p) => p.state === "failed") }),
    (a, b) => a.usage === b.usage && a.presence === b.presence && a.waking === b.waking && a.name === b.name && shallowEqual(a.failed, b.failed),
  );
  const todo = useStore(handle.transcript, (t) => latestTodo(t.entries));
  const diffStat = useStore(handle.diffStat);
  const secrets = useStore(handle.secretRequests);
  const capabilities = useWorkspace((ws) => (view ? ws.deviceById.get(view.deviceId)?.device.capabilities : undefined));
  const [failure, setFailure] = useState<string | undefined>(undefined);
  const [restore, setRestore] = useState<{ text: string; nonce: number } | undefined>(undefined);

  // What the session was last run with, else the last choice made in this browser.
  const [fallback] = useState(rememberedConfig);
  // The chat row has no "Accept edits": this browser remembers it per session.
  const [accept, setAccept] = useState(() => acceptsEdits(localStore(), chatId));
  const rowConfig = view?.chat.config;
  const config = useMemo(() => withAutoApprove(rowConfig ?? fallback, rowConfig ? accept : fallback.autoApprove), [rowConfig, fallback, accept]);
  const onConfigChange = useCallback(
    (next: ChatConfig) => {
      rememberConfig(next);
      const accepts = next.sandbox === "workspace-write" && next.autoApprove === true;
      setAccept(accepts);
      rememberAcceptEdits(localStore(), chatId, accepts);
      backend.setSessionConfig(chatId, next).catch((e: unknown) => setFailure(message(e, "Couldn’t change the model.")));
    },
    [backend, chatId],
  );

  const submit = async ({ text, images, mode }: PillSubmit) => {
    setFailure(undefined);
    // H16: a message with a bug chip goes to that bug, not to this session.
    try {
      if (await handOff(backend, text, { source: chatId, attachments: images.length })) return;
    } catch (e) {
      if (!(e instanceof NothingToHand)) setFailure(message(e, "Couldn’t send the message."));
      throw e;
    }
    try {
      if (mode === "queue") {
        const deviceId = view?.deviceId;
        const uploaded: string[] = [];
        if (images.length > 0) {
          if (deviceId === undefined) throw new Error("Couldn’t attach the files because the session’s computer isn’t known yet.");
          for (const image of images) uploaded.push((await backend.uploadImage(deviceId, image.file, image.name)).path);
        }
        await handle.queueMessage({ text, attachments: uploaded.length > 0 ? uploaded : undefined });
      } else {
        await handle.send({ text, images: images.length > 0 ? images : undefined, config });
      }
    } catch (e) {
      // A send that left a bubble behind is retried or discarded there; the draft is done.
      const kept = mode === "send" && handle.transcript.get().pendingSends.some((p) => p.state === "failed");
      if (kept) return;
      setFailure(message(e, mode === "queue" ? "Couldn’t queue the message." : "Couldn’t send the message."));
      throw e;
    }
  };

  const scope: CatalogScope = { chatId };
  const bugTold = useWorkspace((ws) => talksTo(ws, chatId)?.name);
  const limit = view?.session?.lastTurnOutcome?.limit;
  const hostLine = host.waking
    ? "Waking the Cloud computer…"
    : host.presence === "asleep"
      ? "This session’s Cloud machine is asleep — it wakes when you send"
      : host.presence === "offline"
        ? `${host.name} is offline — messages send when it’s back`
        : undefined;

  // Reuse this keyed child while the normal composer is visible during acknowledgement.
  // A refused or timed-out answer can then reappear with its own text, picks and error.
  const panel = question && <QuestionPanel key={question.requestId} question={question} handle={handle} />;
  if (question && !question.answering) {
    return (
      <div className="cmp">
        {panel}
        <Footer usage={host.usage} diffStat={diffStat} view={view} />
      </div>
    );
  }

  return (
    <div className="cmp">
      {panel}
      <div className="cmp-trays">
        <ContinuedTray chatId={chatId} />
        {view?.sandbox ? <SandboxTray chatId={chatId} record={view.sandbox} hostOnline={view.devicePresence === "online" || view.devicePresence === "unknown"} /> : null}
        {todo ? <TodoTray chatId={chatId} items={todo} live={activity.busy} /> : null}
        {queue.items.length > 0 ? <QueueTray items={queue.items} handle={handle} canSteer={activity.canSteer} /> : null}
        {limit ? <LimitStrip limit={limit} handle={handle} onError={setFailure} /> : null}
        {secrets.map((request) => (
          <SecretNotice key={request.id} request={request} hostName={host.name || view?.deviceName || "the session’s computer"} />
        ))}
        {host.failed.map((send) => (
          <FailedSend
            key={send.messageId}
            send={send}
            handle={handle}
            onDiscard={(text) => text && setRestore((prev) => ({ text, nonce: (prev?.nonce ?? 0) + 1 }))}
            onError={setFailure}
          />
        ))}
      </div>
      <Pill
        draftKey={chatId}
        deviceId={view?.deviceId}
        deviceName={view?.deviceName}
        config={config}
        onConfigChange={onConfigChange}
        scope={scope}
        activity={activity}
        referencesSupported={capabilities?.includes(CAP.composerReferences) ?? false}
        onSubmit={submit}
        onStop={() => handle.stop().catch((e: unknown) => setFailure(message(e, "Couldn’t stop the session.")))}
        restore={restore}
        autoFocus={autoFocus}
        bugMentions={{ own: chatId }}
        placeholder={replyPlaceholder(view?.harness ?? rowConfig?.harness, bugTold)}
      />
      <Footer usage={host.usage} diffStat={diffStat} view={view} note={failure ?? hostLine} noteTone={failure ? "danger" : "muted"} onDismiss={failure ? () => setFailure(undefined) : undefined} />
    </div>
  );
}

// ───────────────────────────── notices above the pill ─────────────────────────────

/** A turn a plan limit stopped: when it resumes, and the two actions (limit_resume.rs). */
function LimitStrip({ limit, handle, onError }: { limit: TurnLimit; handle: SessionHandle; onError: (message: string) => void }) {
  const now = useNow(15_000);
  const [busy, setBusy] = useState(false);
  const copy = limitCopy(limit, now);
  const act = (action: "cancel" | "resumeNow") => {
    setBusy(true);
    handle
      .limitResume(action)
      .catch((e: unknown) => onError(message(e, "Couldn’t resume the session.")))
      .finally(() => setBusy(false));
  };
  return (
    <div className="cmp-tray cmp-notice" role="status">
      <span className="cmp-notice-text">
        <span className="cmp-notice-headline">{copy.headline}</span>
        {copy.detail ? <span className="cmp-notice-detail truncate">{copy.detail}</span> : null}
      </span>
      <Button size="sm" disabled={busy} onClick={() => act("cancel")}>
        {copy.dismiss}
      </Button>
      <Button size="sm" variant="subtle" disabled={busy} onClick={() => act("resumeNow")}>
        Resume now
      </Button>
    </div>
  );
}

/** The agent waits for a secret. The browser can show the card but not answer it. */
function SecretNotice({ request, hostName }: { request: SecretRequest; hostName: string }) {
  return (
    <div className="cmp-tray cmp-notice cmp-secret" role="status">
      <span className="cmp-notice-tile">
        <Icon name="key-minimalistic" size={13} />
      </span>
      <span className="cmp-notice-text cmp-notice-stack">
        <span className="cmp-notice-headline truncate">{request.label}</span>
        {request.reason ? <span className="cmp-notice-detail">{request.reason}</span> : null}
        <span className="cmp-notice-detail cmp-notice-strong">Answer this on {hostName}. Secrets can’t be entered in the browser.</span>
      </span>
    </div>
  );
}

function FailedSend({ send, handle, onDiscard, onError }: { send: PendingSend; handle: SessionHandle; onDiscard: (text: string | undefined) => void; onError: (message: string) => void }) {
  const [busy, setBusy] = useState(false);
  return (
    <div className="cmp-tray cmp-notice cmp-failed" role="alert">
      <span className="cmp-notice-text cmp-notice-stack">
        <span className="cmp-notice-headline">Not delivered</span>
        {send.error ? <span className="cmp-notice-detail">{send.error.message}</span> : null}
      </span>
      <Button size="sm" disabled={busy} onClick={() => onDiscard(handle.discardSend(send.messageId))}>
        Discard
      </Button>
      <Button
        size="sm"
        variant="subtle"
        disabled={busy}
        onClick={() => {
          setBusy(true);
          handle
            .retrySend(send.messageId)
            .catch((e: unknown) => onError(message(e, "Couldn’t send the message.")))
            .finally(() => setBusy(false));
        }}
      >
        Retry
      </Button>
    </div>
  );
}

// ───────────────────────────── footer: 24px ─────────────────────────────

interface FooterProps {
  usage: { tokens: number | null; window: number | null } | null;
  diffStat: { additions: number; deletions: number; files: number } | null;
  view: ReturnType<typeof useSessionView>;
  note?: string;
  noteTone?: "muted" | "danger";
  onDismiss?: () => void;
}

function Footer({ usage, diffStat, view, note, noteTone = "muted", onDismiss }: FooterProps) {
  const simple = useSimpleInterface();
  const found = contextRing(usage?.tokens, usage?.window);
  // The simpler interface keeps the ring out of the way until the window is filling up.
  const ring = found && showsContextRing(simple, found.percent) ? found : null;
  const pr = view?.pullRequest;
  return (
    <div className="cmp-footer">
      {note ? (
        <span className="cmp-footer-note truncate" data-tone={noteTone} role={noteTone === "danger" ? "alert" : "status"} title={note}>
          {note}
        </span>
      ) : null}
      {note && onDismiss ? (
        <button type="button" className="cmp-footer-dismiss" aria-label="Dismiss" onClick={onDismiss}>
          <Icon name="close" size={10} />
        </button>
      ) : null}
      <span className="cmp-spacer" />
      {ring && usage?.tokens !== null && usage?.tokens !== undefined && usage.window ? (
        <Tooltip label={`${ring.percent}% of the context window used${SEP}${compactCount(usage.tokens)} of ${compactCount(usage.window)} tokens`} side="top">
          <span className="cmp-footer-item cmp-ring" data-tone={ring.tone} tabIndex={0} role="img" aria-label={`${ring.percent}% of the context window used`}>
            <svg width="14" height="14" viewBox="0 0 14 14" aria-hidden="true">
              <circle className="cmp-ring-track" cx="7" cy="7" r="5.25" />
              <circle className="cmp-ring-fill" cx="7" cy="7" r="5.25" pathLength={100} strokeDasharray={`${Math.max(ring.fraction * 100, 2)} 100`} />
            </svg>
            {ring.percent}%
          </span>
        </Tooltip>
      ) : null}
      {diffStat && diffStat.files > 0 ? (
        <Tooltip label={`${diffStat.files} changed file${diffStat.files === 1 ? "" : "s"}`} side="top">
          <button type="button" className="cmp-footer-item cmp-footer-button" aria-description={`${diffStat.additions} lines added, ${diffStat.deletions} removed`} onClick={() => openSurface("changes")}>
            <span className="visually-hidden">Open changes </span>
            <span className="cmp-add">+{diffStat.additions}</span>
            <span className="cmp-del">−{diffStat.deletions}</span>
          </button>
        </Tooltip>
      ) : null}
      {pr ? (
        <Tooltip label={pr.title} side="top">
          <button type="button" className={`cmp-footer-item cmp-footer-button cmp-pr-${pr.state}`} aria-label={`Open pull request #${pr.number}, ${pr.state}`} onClick={() => openSurface("pullRequest")}>
            <Icon name="pull-request" size={12} />#{pr.number}
          </button>
        </Tooltip>
      ) : null}
    </div>
  );
}

const SEP = " · ";

// ───────────────────────────── draft composer (new session) ─────────────────────────────

export interface DraftComposerProps {
  /** The computer whose agents and models fill the picker. Undefined: none chosen yet. */
  deviceId: string | undefined;
  config: ChatConfig;
  onConfigChange: (config: ChatConfig) => void;
  /**
   * Resolve to clear the draft; reject to keep it (the caller reports the error). `text`
   * carries accepted "/" and "@" completions already encoded for the host; `images` are
   * the attached files, for `NewSessionInput.images`.
   */
  onSubmit: (input: { text: string; images?: ImageUpload[] }) => Promise<void>;
  /** Why sending is not possible right now, as a sentence; disables Send. */
  blocked?: string;
  placeholder?: string;
  autoFocus?: boolean;
  /** For the picker's messages ("… isn’t installed on {deviceName}"). */
  deviceName?: string;
  /** Where "/" and "@" look things up: the chosen project's folder. */
  scope?: CatalogScope;
  /** The key the draft is kept under for the visit. Default: the new-session draft. */
  draftKey?: string;
}

const IDLE_ACTIVITY: Pick<SessionActivity, "busy" | "stopping" | "canQueue"> = { busy: false, stopping: false, canQueue: false };

/** The canvas composer: always expanded, at most 768 wide. The caller lays out chips around it. */
export function DraftComposer({ deviceId, deviceName, config, onConfigChange, onSubmit, blocked, placeholder, autoFocus, scope, draftKey = "new" }: DraftComposerProps) {
  const capabilities = useWorkspace((ws) => (deviceId !== undefined ? ws.deviceById.get(deviceId)?.device.capabilities : undefined));
  return (
    <Pill
      draftKey={draftKey}
      deviceId={deviceId}
      deviceName={deviceName}
      config={config}
      onConfigChange={onConfigChange}
      scope={scope}
      activity={IDLE_ACTIVITY}
      blocked={blocked}
      referencesSupported={capabilities?.includes(CAP.composerReferences) ?? false}
      onSubmit={({ text, images }) => onSubmit({ text, images: images.length > 0 ? images : undefined })}
      placeholder={placeholder}
      autoFocus={autoFocus}
    />
  );
}
