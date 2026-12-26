// The todo tray: the agent's latest checklist above the composer (docs/todo-panel.md).
// Collapsed it reads "Todo · 2/5" and the item being worked on; expanded it lists every
// item, folding long lists to a window of three around the current one. Nothing here
// takes focus.

import { useEffect, useRef, useState } from "react";
import type { TodoItem } from "../../lib/model/types";
import { Icon, IconButton, Tooltip, Wings } from "../primitives";
import { todoRows, todoSignature, todoStatus, todoSummary } from "./logic";

// Open state and dismissals live for the visit, per session (the desktop keeps them in
// memory for the app run).
const openChoice = new Map<string, boolean>();
const dismissed = new Map<string, string>();

export interface TodoTrayProps {
  chatId: string;
  items: readonly TodoItem[];
  /** The turn is live: the current item spins. */
  live: boolean;
}

export function TodoTray({ chatId, items, live }: TodoTrayProps) {
  const summary = todoSummary(items);
  const signature = todoSignature(items);
  const [, rerender] = useState(0);
  const [reveal, setReveal] = useState({ earlier: false, later: false });
  const wasDone = useRef(summary.allDone);

  // When the last item completes and the turn is idle, an explicit choice is reset once,
  // so the tray tidies itself to the compact done state.
  useEffect(() => {
    if (summary.allDone && !wasDone.current && !live) {
      openChoice.delete(chatId);
      rerender((n) => n + 1);
    }
    if (!live || !summary.allDone) wasDone.current = summary.allDone;
  }, [summary.allDone, live, chatId]);

  if (dismissed.get(chatId) === signature) return null;
  const open = openChoice.get(chatId) ?? !summary.allDone;
  const toggle = () => {
    openChoice.set(chatId, !open);
    rerender((n) => n + 1);
  };
  const current = summary.current !== undefined ? items[summary.current] : undefined;
  const rows = open ? todoRows(items, reveal) : [];

  return (
    <div className="cmp-tray cmp-todo">
      <div className="cmp-todo-head">
        <Tooltip label={open ? "Hide" : "Show"} side="top">
          <button type="button" className="cmp-todo-toggle" aria-expanded={open} aria-label={`${summary.label}${summary.allDone ? ", all done" : ""}. ${open ? "Hide" : "Show"} the list`} onClick={toggle}>
            <Icon name="checklist" size={13} />
            <span className="cmp-todo-label">{summary.label}</span>
            {summary.allDone ? <span className="cmp-todo-current">· All done</span> : !open && current ? <span className="cmp-todo-current truncate">· {current.text}</span> : null}
            <Icon name="alt-arrow-down" size={12} className="cmp-todo-caret" />
          </button>
        </Tooltip>
        {summary.allDone ? (
          <IconButton
            icon="close"
            label="Dismiss"
            size={22}
            iconSize={11}
            tooltipSide="top"
            onClick={() => {
              dismissed.set(chatId, signature);
              rerender((n) => n + 1);
            }}
          />
        ) : null}
      </div>
      {open ? (
        <ul className="cmp-todo-list" aria-label="Todo">
          {rows.map((row) => {
            if (row.kind === "item") {
              const item = items[row.index] as TodoItem;
              const status = todoStatus(item);
              return (
                <li key={row.index} className="cmp-todo-item" data-status={status}>
                  <span className="cmp-todo-glyph">
                    {status === "completed" ? <Icon name="check" size={12} label="Done" /> : status === "inProgress" && live ? <Wings label="In progress" /> : <i data-current={status === "inProgress" || undefined} />}
                  </span>
                  <span className="cmp-todo-text">{item.text}</span>
                </li>
              );
            }
            const key = row.kind;
            return (
              <li key={key}>
                <button type="button" className="cmp-todo-fold" aria-expanded={row.open} onClick={() => setReveal((r) => ({ ...r, [key]: !r[key] }))}>
                  {row.count} {key}
                </button>
              </li>
            );
          })}
        </ul>
      ) : null}
    </div>
  );
}
