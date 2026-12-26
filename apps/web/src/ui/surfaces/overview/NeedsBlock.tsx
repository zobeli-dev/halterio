// The Overview's "Needs you" (overview.rs; needs.rs; answer.rs): the bug's digest lines first,
// then the crew sessions that wait or failed and that no line names. A line that names a crew
// session opens it. A line that offers answers (H10) has them as buttons: a tap sends the bug
// an ordinary message from the person, quoting the line and giving the answer
// (`answerMessage`), through its queue, so it waits for a running turn as a typed one would.

import { useEffect, useMemo } from "react";
import { useBackend } from "../../../app/hooks";
import { userError, ACTION } from "../../../lib/backend/backend";
import { inConversation, type HiveBug } from "../../../lib/model/hive";
import { answerMessage } from "../../../lib/model/hive-needs";
import type { ChatIndicator } from "../../../lib/model/types";
import { useStore } from "../../../lib/store";
import { toastError } from "../../primitives";
import { answered, choicesState, forget, markQueued, markSending, pruneAnswered } from "../../hive/answered";
import type { CrewRow } from "../../hive/logic";
import type { Need } from "../../hive/needs";
import { CrewLine } from "./CrewLine";

export interface NeedsBlockProps {
  chatId: string;
  bug: HiveBug;
  needs: readonly Need[];
  /** The bug's own status: while it waits on its question, answers from the list wait too. */
  indicator: ChatIndicator;
  onOpenCrew: (crewId: string) => void;
  onCrewMenu: (row: CrewRow, x: number, y: number) => void;
  /** H13: open one of the bug's other conversations, where its line is answered. */
  onOpenThread?: (chatId: string) => void;
  /** H13: a conversation's title, for the "· in “…”" after its line. */
  threadTitle?: (chatId: string) => string | undefined;
}

export function NeedsBlock({ chatId, bug, needs, indicator, onOpenCrew, onCrewMenu, onOpenThread, threadTitle }: NeedsBlockProps) {
  const backend = useBackend();
  const sent = useStore(answered, (all) => all.get(chatId));
  // The bug's transcript, to know when an answer reached it: the Overview shows in the bug's own pane.
  const entries = useStore(backend.session(chatId).transcript, (t) => (t.phase === "ready" ? t.entries : undefined));
  const ids = useMemo(() => (entries ? new Set(entries.map((e) => e.id)) : undefined), [entries]);
  const lines = bug.needs ?? [];
  useEffect(() => {
    pruneAnswered(chatId, { needs: lines, ...(bug.needsAt !== undefined ? { needsAt: bug.needsAt } : {}), indicator, ...(ids ? { transcriptIds: ids } : {}) });
  }, [chatId, lines, bug.needsAt, indicator, ids, sent]);

  const answer = (text: string, choice: string) => {
    if (choicesState(answered.get().get(chatId), text, indicator).kind !== "open") return;
    markSending(chatId, text, choice, bug.needsAt);
    backend
      .session(chatId)
      .queueMessage({ text: answerMessage(text, choice) })
      .then(
        ({ id }) => markQueued(chatId, text, id),
        (e: unknown) => {
          forget(chatId, text);
          toastError(userError(ACTION.answer, e));
        },
      );
  };

  if (needs.length === 0) return <p className="ov-quiet">Nothing needs you</p>;
  return (
    <>
      {needs.map((need, ix) => {
        if (need.kind === "crew") return <CrewLine key={need.row.chatId} row={need.row} onOpen={() => onOpenCrew(need.row.chatId)} onMenu={(x, y) => onCrewMenu(need.row, x, y)} />;
        if (need.from !== undefined) {
          // A line one of the bug's other conversations listed (H13, `render_thread_need`): its
          // answers stay in its words, since a tap would send them to the bug's own session, not
          // the conversation that asked; a click opens that conversation, where it is answered.
          const from = need.from;
          const text = need.choices.length > 0 ? `${need.text} [${need.choices.join(" | ")}]` : need.text;
          return (
            <div key={`d${ix}`} className="ov-need sb-status-needs-you" data-testid={`hive-overview-need-${ix}`}>
              <button type="button" className="ov-need-line" onClick={() => (onOpenThread ? onOpenThread(from) : onOpenCrew(from))}>
                <span className="ov-dot" aria-hidden="true" />
                <span className="ov-need-body">
                  <span className="ov-need-text ov-need-clamp">{text}</span>
                  {threadTitle?.(from) !== undefined ? <span className="ov-in-conversation">{inConversation(threadTitle(from) as string)}</span> : null}
                </span>
              </button>
            </div>
          );
        }
        const state = choicesState(sent, need.text, indicator);
        const crew = need.crew;
        const body = (
          <>
            <span className="ov-dot" aria-hidden="true" />
            <span className="ov-need-body">
              <span className={need.choices.length > 0 ? "ov-need-text" : "ov-need-text ov-need-clamp"}>{need.text}</span>
            </span>
          </>
        );
        return (
          <div key={`d${ix}`} className="ov-need sb-status-needs-you" data-testid={`hive-overview-need-${ix}`}>
            {crew !== undefined ? (
              <button type="button" className="ov-need-line" onClick={() => onOpenCrew(crew)}>
                {body}
              </button>
            ) : (
              <div className="ov-need-line">{body}</div>
            )}
            {need.choices.length > 0 ? (
              <div className="ov-need-answers">
                <div className="ov-choices" role="group" aria-label="Answers">
                  {need.choices.map((choice, n) => {
                    const chosen = state.kind === "sent" && state.choice === choice;
                    return (
                      <button
                        key={n}
                        type="button"
                        className="ov-choice"
                        data-state={state.kind === "open" ? "open" : chosen ? "chosen" : "quiet"}
                        aria-disabled={state.kind !== "open" || undefined}
                        aria-pressed={state.kind === "sent" ? chosen : undefined}
                        title={choice}
                        data-testid={`hive-need-${ix}-choice-${n}`}
                        onClick={() => {
                          if (state.kind === "open") answer(need.text, choice);
                        }}
                      >
                        <span className="truncate">{choice}</span>
                      </button>
                    );
                  })}
                </div>
                {state.kind !== "open" ? (
                  <div className="ov-need-hint truncate" data-testid={`hive-need-${ix}-hint`}>
                    {state.kind === "asking" ? "Answer its question first" : `Sent: ${state.choice}`}
                  </div>
                ) : null}
              </div>
            ) : null}
          </div>
        );
      })}
    </>
  );
}
