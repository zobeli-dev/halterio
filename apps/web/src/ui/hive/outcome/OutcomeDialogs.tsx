// The three dialogs of an outcome (H20, docs/design/hive.md §10): approve how it is measured,
// set the goal, end it. Mounted once, in the shell (../HiveDialogs.tsx).
//
// The approval is the one place a command is let run: it shows the whole command, where it
// runs, how often and for how long, all editable, and "Track it" sends exactly that.

import { useId, useLayoutEffect, useRef, useState, type ReactNode } from "react";
import { useBackend, useWorkspace } from "../../../app/hooks";
import { MEASURE_EVERY, latestValue, outcomeValue, type MeasureEvery } from "../../../lib/model/hive-outcome";
import { Button, Dialog, SegmentedControl, TextField, toast, toastError } from "../../primitives";
import { bugName } from "../logic";
import { place } from "../where";
import { closeOutcomeDialog, closeOutcomeDialogOf, useOutcomeDialog, type OutcomeDialogMode } from "./dialog";
import { alreadyMet, approvalOf, approveForm, approveProblem, goalForm, goalOf, outcomeFolder } from "./form";
import "./outcome.css";

export function OutcomeDialogs() {
  const mode = useOutcomeDialog();
  if (!mode) return null;
  const key = `${mode.kind}:${mode.chatId}:${mode.outcome.id}`;
  if (mode.kind === "approve") return <ApproveDialog key={key} mode={mode} />;
  if (mode.kind === "goal") return <GoalDialog key={key} mode={mode} />;
  return <EndDialog key={key} mode={mode} />;
}

/** The bug's name, its computer's and the folder its host measures in. */
function usePlace(chatId: string): { name: string; computer: string; folder: string | undefined } {
  const ws = useWorkspace();
  const view = ws.byId.get(chatId);
  return { name: view ? bugName(view) : "The bug", computer: view ? place(ws, view.deviceId) : "its computer", folder: view ? outcomeFolder(ws, view.chat) : undefined };
}

const Problem = ({ children }: { children: ReactNode }) => (
  <p className="oc-problem" role="alert">
    {children}
  </p>
);

const EVERY_LABEL: Readonly<Record<MeasureEvery, string>> = { hour: "Hour", day: "Day", week: "Week" };

/** Keeps the box as tall as its text at any width, so no part of a command is out of sight:
 *  the dialog scrolls, not the box. */
function useWholeText(text: string) {
  const ref = useRef<HTMLTextAreaElement>(null);
  useLayoutEffect(() => {
    const el = ref.current;
    if (!el) return;
    const fit = () => {
      el.style.height = "auto";
      el.style.height = `${el.scrollHeight + el.offsetHeight - el.clientHeight}px`;
    };
    fit();
    // Its width settles after the first layout (the dialog's scrollbar), and its font may load late.
    let live = true;
    void document.fonts?.ready.then(() => live && fit());
    let width = el.clientWidth;
    const seen = new ResizeObserver(() => {
      if (el.clientWidth === width) return;
      width = el.clientWidth;
      fit();
    });
    seen.observe(el);
    return () => {
      live = false;
      seen.disconnect();
    };
  }, [text]);
  return ref;
}

function ApproveDialog({ mode }: { mode: OutcomeDialogMode }) {
  const { chatId, outcome } = mode;
  const backend = useBackend();
  const { name, computer, folder } = usePlace(chatId);
  const [form, setForm] = useState(() => approveForm(outcome));
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | undefined>(undefined);
  const commandId = useId();
  const commandBox = useWholeText(form.command);
  const checked = approvalOf(outcome, form);
  const change = (next: Partial<typeof form>) => {
    setForm((f) => ({ ...f, ...next }));
    setProblem(undefined);
  };
  const track = async () => {
    if (!("approval" in checked) || busy) return;
    setBusy(true);
    setProblem(undefined);
    try {
      await backend.hive.approveOutcome(chatId, { ...checked.approval, ...(folder !== undefined ? { folder } : {}) });
      closeOutcomeDialogOf(mode);
    } catch (e) {
      setProblem(approveProblem(e, computer));
      setBusy(false);
    }
  };
  const said = problem ?? ("problem" in checked ? checked.problem : undefined);
  return (
    <Dialog
      open
      onClose={closeOutcomeDialog}
      title={`Track “${outcome.title}”?`}
      width={520}
      actions={
        <>
          <Button onClick={closeOutcomeDialog}>Cancel</Button>
          <Button variant="primary" disabled={busy || !("approval" in checked)} onClick={() => void track()}>
            {busy ? "Starting…" : "Track it"}
          </Button>
        </>
      }
    >
      <p>
        {name} proposes this command. Its last line is the number. {outcome.better === "lower" ? "Lower" : "Higher"} is better.
      </p>
      {outcome.why !== undefined ? <p className="oc-why">{outcome.why}</p> : null}
      <div>
        <label htmlFor={commandId} className="field-label">
          Command
        </label>
        <textarea ref={commandBox} id={commandId} className="oc-command" rows={3} spellCheck={false} autoCapitalize="off" autoCorrect="off" value={form.command} onChange={(e) => change({ command: e.target.value })} aria-describedby={`${commandId}-where`} />
        <p id={`${commandId}-where`} className="oc-where">
          Runs on {computer}
          {folder !== undefined ? (
            <>
              , in <code>{folder}</code>
            </>
          ) : null}
          , as you and without a sandbox. {name} can’t change it afterwards.
        </p>
      </div>
      <div className="oc-fields">
        <div className="oc-every">
          <span className="field-label">Every</span>
          <SegmentedControl label="How often it is measured" value={form.every} onChange={(every) => change({ every })} options={MEASURE_EVERY.map((value) => ({ value, label: EVERY_LABEL[value] }))} />
        </div>
        <TextField label="Time limit" inputMode="numeric" value={form.timeoutSecs} onChange={(e) => change({ timeoutSecs: e.target.value })} trailing={<span className="oc-unit">seconds</span>} />
      </div>
      {said !== undefined ? <Problem>{said}</Problem> : null}
    </Dialog>
  );
}

function GoalDialog({ mode }: { mode: OutcomeDialogMode }) {
  const { chatId, outcome } = mode;
  const backend = useBackend();
  const { name } = usePlace(chatId);
  const [form, setForm] = useState(() => goalForm(outcome));
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | undefined>(undefined);
  const now = latestValue(outcome) ?? outcome.baseline;
  const goal = goalOf(form);
  const fresh = outcome.target === undefined;
  const suggested = fresh && outcome.suggestedTarget !== undefined;
  const change = (next: Partial<typeof form>) => {
    setForm((f) => ({ ...f, ...next }));
    setProblem(undefined);
  };
  const save = async () => {
    if (busy) return;
    if ("problem" in goal) return setProblem(goal.problem);
    setBusy(true);
    setProblem(undefined);
    try {
      await backend.hive.changeOutcome(chatId, { kind: "setGoal", id: outcome.id, ...goal });
      closeOutcomeDialogOf(mode);
    } catch (e) {
      setProblem(e instanceof Error && e.message !== "" ? e.message : "Couldn’t set the goal. Try again.");
      setBusy(false);
    }
  };
  const onEnter = (e: React.KeyboardEvent) => {
    if (e.key !== "Enter") return;
    e.preventDefault();
    void save();
  };
  return (
    <Dialog
      open
      onClose={closeOutcomeDialog}
      title={fresh ? "Set a goal" : "Edit goal"}
      width={420}
      actions={
        <>
          <Button onClick={closeOutcomeDialog}>Cancel</Button>
          <Button variant="primary" disabled={busy} onClick={() => void save()}>
            {fresh ? "Set goal" : "Save"}
          </Button>
        </>
      }
    >
      <p>
        {outcome.title}
        {now !== undefined ? `: ${outcomeValue(outcome, now)} now.` : "."} {outcome.better === "lower" ? "Lower" : "Higher"} is better.
        {suggested ? ` ${name} suggested what’s below.` : ""}
      </p>
      <div className="oc-fields">
        <TextField
          label={outcome.better === "lower" ? "Get it to, or less" : "Get it to, or more"}
          inputMode="decimal"
          data-autofocus=""
          value={form.target}
          onChange={(e) => change({ target: e.target.value })}
          onKeyDown={onEnter}
          trailing={outcome.unit !== undefined ? <span className="oc-unit">{outcome.unit}</span> : undefined}
        />
        <TextField label="Turns a week, at most" inputMode="numeric" value={form.weeklyTurns} onChange={(e) => change({ weeklyTurns: e.target.value })} onKeyDown={onEnter} />
      </div>
      <p>
        {"target" in goal && alreadyMet(outcome, goal.target, now)
          ? "The number is there already: this counts as reached at the next measurement."
          : `${name} works toward it by itself, one step a day. When the week’s turns are used it stops starting work and asks you. Messages from you still go through.`}
      </p>
      {problem !== undefined ? <Problem>{problem}</Problem> : null}
    </Dialog>
  );
}

function EndDialog({ mode }: { mode: OutcomeDialogMode }) {
  const { chatId, outcome } = mode;
  const backend = useBackend();
  const { name } = usePlace(chatId);
  const [busy, setBusy] = useState(false);
  return (
    <Dialog
      open
      onClose={closeOutcomeDialog}
      title="End this outcome?"
      actions={
        <>
          <Button onClick={closeOutcomeDialog}>Cancel</Button>
          <Button
            variant="danger"
            disabled={busy}
            onClick={() => {
              setBusy(true);
              backend.hive.changeOutcome(chatId, { kind: "end", id: outcome.id }).then(
                () => {
                  closeOutcomeDialogOf(mode);
                  toast(`Ended “${outcome.title}”`);
                },
                (e: unknown) => {
                  setBusy(false);
                  toastError(e);
                },
              );
            }}
          >
            End outcome
          </Button>
        </>
      }
    >
      <p>
        {name} stops measuring “{outcome.title}” and working on it, and its measurements are deleted. {name} and its crew stay as they are.
      </p>
    </Dialog>
  );
}
