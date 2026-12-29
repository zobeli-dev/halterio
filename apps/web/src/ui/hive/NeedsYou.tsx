// "Needs you", for one bug (its Overview) or all of them (the Hive page): what an outcome
// asks (H20), the lines of each digest that still ask, then crew that wait or failed
// (./bugNeeds.ts). One component, so a line is answered the same way in both.
//
// A line that offers answers (H10) has them as buttons: a tap sends an ordinary message from
// the person, quoting the line and giving the answer (`answerMessage`), through the queue of
// the session that asked: the bug's own, or the conversation that listed the line (H13). The
// one the bug suggests is filled, where it stands (H19). "Later" puts a line off or lets it
// go; those are folded under "2 put off". An outcome's command is never approved here:
// "Review…" opens the dialog that shows it (./outcome/OutcomeDialogs.tsx).

import { useEffect, useMemo, useRef, useState, type ReactNode } from "react";
import { useBackend, useWorkspace } from "../../app/hooks";
import { usePaneDocks } from "../../app/layout";
import { ACTION, userError } from "../../lib/backend/backend";
import { inConversation } from "../../lib/model/hive";
import { answerMessage, needKey } from "../../lib/model/hive-needs";
import { threadTitle } from "../../lib/model/hive-threads";
import { askedAt, type OutcomeNeed } from "../../lib/model/hive-outcome";
import { formatTimeAgo } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { Icon, MenuButton, toast, toastError, type MenuItem } from "../primitives";
import { snoozePresets, wakeLabel } from "../sidebar/model";
import { FacePlate } from "./Face";
import { answered, choicesState, forget, markQueued, markSending, pruneAnswered } from "./answered";
import { ASK_BUTTONS, askButtonLabel, type AskButton, type BugNeeds, type HiddenLine, type LineNeed } from "./bugNeeds";
import { bugName, type CrewRow } from "./logic";
import { changeOutcome } from "./outcome/actions";
import { openOutcomeDialog } from "./outcome/dialog";
import { openBug } from "./HiveSection";
import "../surfaces/overview/overview.css";
import "./needs.css";

export interface NeedsYouProps {
  bugs: readonly BugNeeds[];
  /** Name and draw the bug each line is about: on the Hive page. */
  named?: boolean;
  onOpenCrew: (bugId: string, crewId: string) => void;
  onOpenThread: (chatId: string) => void;
  /** The Overview draws a crew row with its menu; without it a row here opens the session. */
  crewRow?: (bugId: string, row: CrewRow) => ReactNode;
}

export function NeedsYou({ bugs, named = false, onOpenCrew, onOpenThread, crewRow }: NeedsYouProps) {
  const list = useRef<HTMLDivElement>(null);
  const putOff = bugs.flatMap((b) => b.putOff.map((line) => ({ bugId: b.chatId, line })));
  const count = bugs.reduce((n, b) => n + b.needs.length, 0);
  // A line that left took the keyboard's place with it: put it on the list.
  const keepFocus = () =>
    requestAnimationFrame(() => {
      if (document.activeElement === null || document.activeElement === document.body) list.current?.focus({ preventScroll: true });
    });
  return (
    <div ref={list} className="ny" tabIndex={-1} role="group" aria-label="Needs you" data-named={named || undefined}>
      {bugs.map((b) => (
        <Watch key={b.chatId} bugId={b.chatId} />
      ))}
      {count === 0 ? <p className="ov-quiet">Nothing needs you</p> : null}
      {bugs.map((b) =>
        b.needs.map((need) => {
          if (need.kind === "outcome") return <OutcomeRow key={`${b.chatId}:outcome`} bugId={b.chatId} need={need} named={named} />;
          if (need.kind === "digest") return <LineRow key={`${b.chatId}:${needKey(need.item)}`} bugId={b.chatId} need={need} named={named} onOpenCrew={onOpenCrew} onOpenThread={onOpenThread} onGone={keepFocus} />;
          if (need.kind === "question")
            return (
              <Row key={`${b.chatId}:question:${need.chatId}`} bugId={b.chatId} named={named} text="Answer its question" note={need.thread !== undefined ? inConversation(need.thread) : undefined} testId={`hive-question-${need.chatId}`}>
                <button type="button" className="ny-button" onClick={() => onOpenThread(need.chatId)}>
                  Answer
                </button>
              </Row>
            );
          if (crewRow) return <div key={need.row.chatId}>{crewRow(b.chatId, need.row)}</div>;
          return (
            <Row key={need.row.chatId} bugId={b.chatId} named={named} tone={need.row.status === "errored" ? "failed" : "needs-you"} text={need.row.title} note={need.row.status === "errored" ? "Failed" : "Waits on your answer"} age={need.row.age} testId={`hive-need-crew-${need.row.chatId}`}>
              <button type="button" className="ny-button" onClick={() => onOpenCrew(b.chatId, need.row.chatId)}>
                Open
              </button>
            </Row>
          );
        }),
      )}
      {putOff.length > 0 ? <PutOff lines={putOff} named={named} onGone={keepFocus} /> : null}
    </div>
  );
}

// ───────────────────────────── one line ─────────────────────────────

interface RowProps {
  bugId: string;
  named: boolean;
  tone?: "needs-you" | "failed";
  text: string;
  /** Said after the bug's name (or alone): "Failed", "· in “Morning check”". */
  note?: string | undefined;
  age?: string | undefined;
  onOpen?: (() => void) | undefined;
  hint?: ReactNode;
  testId: string;
  children?: ReactNode;
}

/** The sidebar's words for a wake time, inside a sentence: "tomorrow 9:00", "Mon 9:00". */
const untilWords = (until: number, now: Date) => wakeLabel(until, now).replace(/^Tomorrow/, "tomorrow");

/** A note that stands alone starts the line: "In “Morning check”", without the dot. */
const sentence = (note: string) => {
  const bare = note.replace(/^· /, "");
  return bare.charAt(0).toUpperCase() + bare.slice(1);
};

function Row({ bugId, named, tone = "needs-you", text, note, age, onOpen, hint, testId, children }: RowProps) {
  const view = useWorkspace((ws) => ws.byId.get(bugId));
  const paneDocks = usePaneDocks();
  const name = view ? bugName(view) : "The bug";
  const body = <span className="ny-text">{text}</span>;
  return (
    <div className={`ny-row sb-status-${tone}`} data-testid={testId}>
      {named && view?.bug ? <FacePlate species={view.bug.species} hue={view.bug.hue} side={28} pitch={2.5} /> : <span className="ov-dot" aria-hidden="true" />}
      <div className="ny-body">
        {onOpen ? (
          <button type="button" className="ny-open" onClick={onOpen}>
            {body}
          </button>
        ) : (
          body
        )}
        {named || note !== undefined ? (
          <div className="ny-by">
            {named ? (
              <button type="button" className="ny-bug" onClick={() => openBug(bugId, paneDocks)}>
                {name}
              </button>
            ) : null}
            {note !== undefined ? <span>{named ? `· ${note.replace(/^· /, "")}` : sentence(note)}</span> : null}
            {named && age !== undefined ? <span className="ny-age">· {age}</span> : null}
          </div>
        ) : null}
        {children ? (
          <div className="ny-buttons" role="group" aria-label={`For “${text}”`}>
            {children}
          </div>
        ) : null}
        {hint}
      </div>
    </div>
  );
}

function LineRow({ bugId, need, named, onOpenCrew, onOpenThread, onGone }: { bugId: string; need: LineNeed; named: boolean; onOpenCrew: NeedsYouProps["onOpenCrew"]; onOpenThread: (chatId: string) => void; onGone: () => void }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const bug = ws.hive.find((b) => b.sessionId === bugId);
  // The conversation that asked takes the answer; one this view no longer knows leaves it to the bug.
  const thread = need.from !== undefined ? ws.byId.get(need.from) : undefined;
  const asker = thread?.id ?? bugId;
  const indicator = ws.byId.get(asker)?.indicator ?? "idle";
  const state = choicesState(
    useStore(answered, (all) => all.get(asker)),
    need.text,
    indicator,
  );

  const answer = (choice: string) => {
    if (choicesState(answered.get().get(asker), need.text, indicator).kind !== "open") return;
    markSending(asker, need.text, choice, bug?.needsAt);
    backend
      .session(asker)
      .queueMessage({ text: answerMessage(need.text, choice) })
      .then(
        ({ id }) => markQueued(asker, need.text, id),
        (e: unknown) => {
          forget(asker, need.text);
          toastError(userError(ACTION.answer, e));
        },
      );
  };
  const later = (how: { until: number } | "letGo") => {
    const said = how === "letGo" ? "Let go. It comes back if the bug writes it differently." : `Put off until ${untilWords(how.until, new Date())}`;
    backend.hive.putOff(bugId, need.item, how).then(
      () => toast(said, { action: { label: "Undo", run: () => void backend.hive.putOff(bugId, need.item, "restore").catch(toastError) } }),
      toastError,
    );
    onGone();
  };

  const crew = need.crew;
  const note = thread ? inConversation(threadTitle(thread)) : undefined;
  return (
    <Row
      bugId={bugId}
      named={named}
      text={need.text}
      note={note}
      age={bug?.needsAt !== undefined ? formatTimeAgo(bug.needsAt, ws.now) : undefined}
      onOpen={crew !== undefined ? () => onOpenCrew(bugId, crew) : thread ? () => onOpenThread(thread.id) : undefined}
      testId={`hive-need-${bugId}-${needKey(need.item)}`}
      hint={
        need.choices.length > 0 && state.kind !== "open" ? (
          <div className="ny-hint truncate" role="status">
            {state.kind === "asking" ? "Answer its question first" : `Sent: ${state.choice}`}
          </div>
        ) : null
      }
    >
      {need.choices.map((choice, ix) => {
        const chosen = state.kind === "sent" && state.choice === choice;
        const suggested = need.suggested === ix;
        return (
          <button
            key={ix}
            type="button"
            className="ny-button"
            data-primary={suggested || undefined}
            data-state={state.kind === "open" ? undefined : chosen ? "chosen" : "quiet"}
            aria-disabled={state.kind !== "open" || undefined}
            aria-pressed={state.kind === "sent" ? chosen : undefined}
            title={choice}
            onClick={() => {
              if (state.kind === "open") answer(choice);
            }}
          >
            <span className="truncate">{choice}</span>
            {suggested ? <span className="ny-suggested">· suggested</span> : null}
          </button>
        );
      })}
      {need.pull !== undefined ? (
        <a className="ny-button" href={need.pull} target="_blank" rel="noreferrer">
          <Icon name="pull-request" size={12} />
          Open pull request
        </a>
      ) : null}
      <LaterMenu text={need.text} onLater={later} />
    </Row>
  );
}

/** "Later": the times a session is snoozed to, and letting the line go. */
function LaterMenu({ text, onLater }: { text: string; onLater: (how: { until: number } | "letGo") => void }) {
  const [now, setNow] = useState(() => new Date());
  const items: MenuItem[] = [
    ...snoozePresets(now).map((p): MenuItem => ({ id: `later-${p.label}`, label: p.label, hint: wakeLabel(p.until, now), onSelect: () => onLater({ until: p.until }) })),
    { type: "separator" },
    { id: "later-let-go", label: "Let it go", description: "It stays away until the bug writes it differently.", onSelect: () => onLater("letGo") },
  ];
  return (
    <MenuButton
      items={items}
      width={240}
      ariaLabel="Later"
      onOpenChange={(open) => open && setNow(new Date())}
      trigger={(props) => (
        <button type="button" className="ny-button ny-later" aria-label={`Later: ${text}`} {...props}>
          Later
        </button>
      )}
    />
  );
}

// ───────────────────────────── what an outcome asks ─────────────────────────────

function OutcomeRow({ bugId, need, named }: { bugId: string; need: OutcomeNeed; named: boolean }) {
  const backend = useBackend();
  const now = useWorkspace((ws) => ws.now);
  const [busy, setBusy] = useState(false);
  const { outcome, ask } = need;
  const at = askedAt(need);
  const press = (button: AskButton) => {
    if (button === "review") openOutcomeDialog({ kind: "approve", chatId: bugId, outcome });
    else if (button === "setGoal" || button === "newTarget") openOutcomeDialog({ kind: "goal", chatId: bugId, outcome });
    else if (button === "end") openOutcomeDialog({ kind: "end", chatId: bugId, outcome });
    else {
      setBusy(true);
      void changeOutcome(backend, bugId, outcome, button).finally(() => setBusy(false));
    }
  };
  return (
    <Row bugId={bugId} named={named} text={need.text} note={ask === "measureFailing" ? outcome.failure : undefined} age={at !== undefined ? formatTimeAgo(at, now) : undefined} testId={`hive-need-${bugId}-outcome`}>
      {ASK_BUTTONS[ask].map((button, ix) => (
        <button key={button} type="button" className="ny-button" data-primary={ix === 0 || undefined} disabled={busy || (button === "measure" && outcome.measuring)} onClick={() => press(button)}>
          {button === "measure" && outcome.measuring ? "Measuring…" : askButtonLabel(button, outcome)}
        </button>
      ))}
    </Row>
  );
}

// ───────────────────────────── put off ─────────────────────────────

function PutOff({ lines, named, onGone }: { lines: readonly { bugId: string; line: HiddenLine }[]; named: boolean; onGone: () => void }) {
  const [open, setOpen] = useState(false);
  return (
    <>
      <button type="button" className="ny-fold" aria-expanded={open} onClick={() => setOpen(!open)}>
        <Icon name="alt-arrow-down" size={12} className="ny-chevron" />
        {lines.length} put off
      </button>
      {open ? lines.map(({ bugId, line }) => <PutOffRow key={`${bugId}:${line.item}`} bugId={bugId} line={line} named={named} onGone={onGone} />) : null}
    </>
  );
}

function PutOffRow({ bugId, line, named, onGone }: { bugId: string; line: HiddenLine; named: boolean; onGone: () => void }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const view = ws.byId.get(bugId);
  const when = line.until === undefined ? "Let go" : `Until ${untilWords(line.until, new Date(ws.now))}`;
  return (
    <div className="ny-row ny-put-off">
      {named && view?.bug ? <FacePlate species={view.bug.species} hue={view.bug.hue} side={28} pitch={2.5} /> : <span className="ov-dot" aria-hidden="true" />}
      <div className="ny-body">
        <span className="ny-text">{line.text}</span>
        <div className="ny-by">
          <span>{named && view ? `${bugName(view)} · ${when}` : when}</span>
        </div>
      </div>
      <button
        type="button"
        className="ny-button"
        aria-label={`Bring back: ${line.text}`}
        onClick={() => {
          void backend.hive.putOff(bugId, line.item, "restore").catch(toastError);
          onGone();
        }}
      >
        Bring back
      </button>
    </div>
  );
}

// ───────────────────────────── an answer on its way ─────────────────────────────

/** Follows the answers this tab sent for `bugId`'s lines: one watcher a session that was answered, and none otherwise. */
function Watch({ bugId }: { bugId: string }) {
  const ws = useWorkspace();
  const waiting = useStore(answered);
  const askers = [bugId, ...ws.hiveThreads.filter((t) => t.bugId === bugId).map((t) => t.sessionId)].filter((id) => waiting.has(id));
  return (
    <>
      {askers.map((id) => (
        <WatchAnswers key={id} bugId={bugId} asker={id} />
      ))}
    </>
  );
}

const NO_LINES: readonly string[] = [];

function WatchAnswers({ bugId, asker }: { bugId: string; asker: string }) {
  const backend = useBackend();
  const sent = useStore(answered, (all) => all.get(asker));
  const bug = useWorkspace((ws) => ws.hive.find((b) => b.sessionId === bugId));
  const indicator = useWorkspace((ws) => ws.byId.get(asker)?.indicator ?? "idle");
  // The transcript of the session that was answered, to know when the answer reached it.
  const entries = useStore(backend.session(asker).transcript, (t) => (t.phase === "ready" ? t.entries : undefined));
  const ids = useMemo(() => (entries ? new Set(entries.map((e) => e.id)) : undefined), [entries]);
  const lines = bug?.needs ?? NO_LINES;
  const needsAt = bug?.needsAt;
  useEffect(() => {
    pruneAnswered(asker, { needs: lines, ...(needsAt !== undefined ? { needsAt } : {}), indicator, ...(ids ? { transcriptIds: ids } : {}) });
  }, [asker, lines, needsAt, indicator, ids, sent]);
  return null;
}
