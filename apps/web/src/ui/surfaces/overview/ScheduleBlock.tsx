// "Schedule" in a bug's Overview (H8; crates/ui/src/shell/hive/schedule.rs): the automations on
// the bug's computer that message it, in plain words, with the next run, the last outcome and
// a switch; a timer an agent proposed waits for approval. The web app has no automation
// editor, so there is no "Add…" (nor H15's "From outside…"): the line under the list asks the
// bug to set one up, filling its composer when that is empty. Read every 30 s while shown;
// looking never wakes a stopped Cloud computer.

import { useState } from "react";
import { useBackend, useWorkspace } from "../../../app/hooks";
import { userError } from "../../../lib/backend/backend";
import { ASK_PREFILL, askLine, timerRows, type TimerRow } from "../../../lib/model/hive-schedule";
import { useStore } from "../../../lib/store";
import { navigate, useRoute } from "../../../app/router";
import { setCompactPane } from "../../../app/layout";
import { contextKey } from "../context";
import { paneActions } from "../store";
import { Icon, toastError } from "../../primitives";
import { prefillComposer } from "../../composer/prefill";
import { place } from "../../hive/where";

const sentenceCase = (t: string) => t.charAt(0).toUpperCase() + t.slice(1);

export function ScheduleBlock({ chatId, name, paused = false }: { chatId: string; name: string; paused?: boolean }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const route = useRoute();
  const timers = useStore(backend.hive.timers(chatId));
  // Switches flipped here, until the host's list agrees or the call fails.
  const [flipped, setFlipped] = useState<ReadonlyMap<string, boolean>>(new Map());
  const view = ws.byId.get(chatId);
  if (!view) return null;
  const device = ws.deviceById.get(view.deviceId);
  const computer = place(ws, view.deviceId);
  const { rows, pending } = timers.data ? timerRows(timers.data, chatId, ws.now, paused) : { rows: [], pending: [] };
  const shownOn = (row: TimerRow) => flipped.get(row.id) ?? row.on;

  const flip = (row: TimerRow) => {
    const on = !shownOn(row);
    setFlipped((m) => new Map(m).set(row.id, on));
    backend.hive.setTimerEnabled(chatId, row.id, on).then(
      () => setFlipped((m) => withOut(m, row.id)),
      (e: unknown) => {
        setFlipped((m) => withOut(m, row.id));
        toastError(e);
      },
    );
  };

  let status: { text: string; danger?: boolean } | undefined;
  if (!timers.data) {
    if (device && device.presence !== "online") status = { text: `${sentenceCase(computer)} is ${device.presence === "asleep" ? "asleep" : "offline"}: its timers show when it’s back` };
    else if (timers.status === "error" && timers.error)
      status = timers.error.code === "outdated" ? { text: `Update ${computer} to see its timers here` } : { text: userError(`read the timers on ${computer}`, timers.error).message, danger: true };
    // As the hive's mind says it (Overview.tsx): no engine reaches the host from this browser.
    else if (timers.status === "idle") status = { text: `Its timers are on ${computer}. They show here when this browser can reach it.` };
    else status = { text: "Reading the timers…" };
  }

  return (
    <>
      <h3 className="ov-heading">
        Schedule
        {rows.length > 0 ? <span className="ov-count">{rows.length}</span> : null}
      </h3>
      {rows.map((row) => {
        const on = shownOn(row);
        return (
          <div key={row.id} className="ov-timer" data-testid={`hive-schedule-${row.id}`}>
            <Icon name="clock-circle" size={12} className="ov-timer-icon" />
            <span className="ov-timer-text">
              <span className="ov-timer-name truncate">{row.name}</span>
              <span className="ov-timer-when truncate">{row.when}</span>
              <span className="ov-timer-line truncate" data-danger={row.line.danger || undefined}>
                {row.line.text}
              </span>
            </span>
            <button type="button" role="switch" aria-checked={on} className="ov-timer-switch" aria-label={on ? `Turn off ${row.name}` : `Turn on ${row.name}`} data-testid={`hive-schedule-switch-${row.id}`} onClick={() => flip(row)}>
              <span className="bug-switch" aria-hidden="true" />
            </button>
          </div>
        );
      })}
      {pending.map((p) => (
        <div key={p.id} className="ov-timer" data-pending="" data-testid={`hive-schedule-pending-${p.id}`}>
          <Icon name="clock-circle" size={12} className="ov-timer-icon" />
          <span className="ov-timer-text">
            <span className="ov-timer-name truncate">{p.name}</span>
            <span className="ov-timer-when">Waiting for your approval</span>
          </span>
        </div>
      ))}
      {status ? (
        <p className={status.danger ? "ov-error" : "ov-quiet"} data-testid="hive-schedule-host-status" role={status.danger ? "alert" : undefined}>
          {status.text}
        </p>
      ) : rows.length === 0 && pending.length === 0 ? (
        <p className="ov-quiet">No timers</p>
      ) : null}
      <button
        type="button"
        className="ov-ask"
        data-testid="hive-schedule-ask"
        onClick={() => {
          // The composer is under the pane on a phone or with the pane maximized: uncover it.
          if (route.name === "session") paneActions.maximize(contextKey({ chatId: route.chatId }), false);
          setCompactPane(null);
          navigate({ name: "session", chatId });
          // After the session's composer is up: it fills in only an empty draft.
          setTimeout(() => prefillComposer(chatId, ASK_PREFILL), 0);
        }}
      >
        {askLine(name, computer)}
      </button>
    </>
  );
}

function withOut(m: ReadonlyMap<string, boolean>, id: string): ReadonlyMap<string, boolean> {
  const next = new Map(m);
  next.delete(id);
  return next;
}
