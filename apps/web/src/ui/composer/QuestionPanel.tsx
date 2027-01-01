// The question panel: it replaces the composer while the agent waits for an answer.
// A paged wizard ("1/3") with options, their details and previews, multi-select, a typed
// answer, Back / Next / Submit and the keys 1–9. specs/theme-assets.md §3.5 (Question);
// behaviour from crates/ui/src/composer.rs (Wizard).

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import type { PendingQuestion, SessionHandle } from "../../lib/backend/backend";
import { Button, Icon, IconButton } from "../primitives";
import { enterAction, newWizard, optionForKey, pageAnswered, previewOption, stepIndex, wizardAnswers, wizardSelect, writtenAnswer, type WizardState } from "./logic";

const AUTO_ADVANCE_MS = 220;

export function QuestionPanel({ question, handle }: { question: PendingQuestion; handle: SessionHandle }) {
  const questions = question.part.questions;
  const [wizard, setWizard] = useState<WizardState>(() => newWizard(questions));
  const [sending, setSending] = useState(false);
  const [failure, setFailure] = useState<string | undefined>(undefined);
  const options = useRef<HTMLDivElement>(null);
  const field = useRef<HTMLTextAreaElement & HTMLInputElement>(null);
  const advance = useRef<ReturnType<typeof setTimeout> | undefined>(undefined);
  const titleId = useId();
  const hintId = useId();
  const overrideId = useId();
  const { page } = wizard;
  const q = questions[page];
  const last = page === questions.length - 1;

  const cancelAdvance = () => clearTimeout(advance.current);
  useEffect(() => () => clearTimeout(advance.current), [question.answering]);
  // Each page starts on its first option (or the text field when there are none).
  useEffect(() => {
    const first = options.current?.querySelector<HTMLElement>("button");
    (first ?? field.current)?.focus({ preventScroll: true });
  }, [page, question.answering]);

  // Keep the draft and page mounted while the host acknowledges the request.
  if (!q || question.answering) return null;
  const picks = wizard.picked[page] ?? [];
  const typed = wizard.typed[page] ?? "";
  const answered = pageAnswered(wizard, questions);
  const overrides = picks.length > 0 && writtenAnswer(q, typed) !== undefined;
  const preview = previewOption(wizard, q);
  const previewText = preview !== undefined ? q.optionDetails?.[preview]?.preview : undefined;

  const goTo = (next: number) => {
    cancelAdvance();
    setWizard((w) => ({ ...w, page: Math.min(questions.length - 1, Math.max(0, next)) }));
  };
  const select = (index: number) => {
    const step = wizardSelect(wizard, questions, index);
    setWizard(step.state);
    cancelAdvance();
    if (step.advance) advance.current = setTimeout(() => goTo(page + 1), AUTO_ADVANCE_MS);
  };
  const setText = (value: string) => {
    cancelAdvance();
    setWizard((w) => ({ ...w, typed: w.typed.map((t, i) => (i === page ? value : t)) }));
  };
  const submit = () => {
    if (sending || !answered) return;
    cancelAdvance();
    setSending(true);
    setFailure(undefined);
    handle
      .respond(question.requestId, wizardAnswers(wizard, questions))
      .catch((e: unknown) => setFailure(e instanceof Error ? e.message : "Couldn’t send the answer."))
      .finally(() => setSending(false));
  };
  const forward = () => {
    if (!answered) return;
    if (last) submit();
    else goTo(page + 1);
  };

  const onPanelKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (sending) return;
    const inField = e.target === field.current;
    const key = { key: e.key, shiftKey: e.shiftKey, altKey: e.altKey, ctrlKey: e.ctrlKey, metaKey: e.metaKey, isComposing: e.nativeEvent.isComposing, keyCode: e.nativeEvent.keyCode };
    if (!inField) {
      const option = optionForKey(key, q.options.length);
      if (option !== undefined) {
        e.preventDefault();
        select(option);
        options.current?.querySelectorAll<HTMLElement>("button")[option]?.focus();
        return;
      }
    }
    // Escape goes back a page, unless the field holds text being typed.
    if (e.key === "Escape" && page > 0 && (!inField || typed === "")) {
      e.preventDefault();
      goTo(page - 1);
      return;
    }
    if ((e.metaKey || e.ctrlKey) && enterAction(key) === "send") {
      e.preventDefault();
      forward();
    }
  };
  const onOptionsKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const buttons = Array.from(e.currentTarget.querySelectorAll<HTMLElement>("button"));
    const at = buttons.indexOf(document.activeElement as HTMLElement);
    if (e.key === "ArrowDown" && at === buttons.length - 1) field.current?.focus();
    else buttons[stepIndex(at < 0 ? 0 : at, buttons.length, e.key === "ArrowDown" ? 1 : -1)]?.focus();
    e.preventDefault();
  };
  const onFieldKey = (e: KeyboardEvent<HTMLElement>) => {
    const action = enterAction({ key: e.key, shiftKey: e.shiftKey, altKey: e.altKey, isComposing: e.nativeEvent.isComposing, keyCode: e.nativeEvent.keyCode });
    // A multiline answer keeps Enter for lines; Ctrl/⌘+Enter moves on (handled by the panel).
    if (action === "send" && !(q.multiline && !e.metaKey && !e.ctrlKey)) {
      e.preventDefault();
      e.stopPropagation();
      forward();
    } else if (e.key === "ArrowUp" && !q.multiline && q.options.length > 0) {
      e.preventDefault();
      const buttons = options.current?.querySelectorAll<HTMLElement>("button");
      buttons?.[buttons.length - 1]?.focus();
    }
  };

  const placeholder = q.options.length === 0 ? "Type your answer…" : picks.length > 0 ? "Type to override selection…" : "Or type your answer…";
  const fieldProps = {
    ref: field,
    className: "cmp-question-input",
    disabled: sending,
    value: typed,
    placeholder,
    "aria-label": "Your own answer",
    "aria-describedby": overrides ? overrideId : undefined,
    onFocus: cancelAdvance,
    onPointerDown: cancelAdvance,
    onChange: (e: { target: { value: string } }) => setText(e.target.value),
    onKeyDown: onFieldKey,
  };

  return (
    <div className="cmp-question frost-composer" role="group" aria-labelledby={titleId} aria-describedby={q.multiSelect ? hintId : undefined} onKeyDown={onPanelKey}>
      <div key={page} className="cmp-question-content">
        <div className="cmp-question-head">
          <span className="cmp-question-header">{q.header || "Question"}</span>
          <span className="cmp-spacer" />
          {questions.length > 1 ? (
            <span className="cmp-question-count" aria-label={`Question ${page + 1} of ${questions.length}`}>
              {page + 1}/{questions.length}
            </span>
          ) : null}
        </div>
        <div id={titleId} className="cmp-question-title">
          {q.question}
        </div>
        {q.multiSelect ? (
          <div id={hintId} className="cmp-question-hint">
            Select one or more options.
          </div>
        ) : null}
        <div className="cmp-question-body">
          {q.options.length > 0 ? (
            <div ref={options} className="cmp-options" role="group" aria-label="Options" onKeyDown={onOptionsKey}>
              {q.options.map((label, i) => {
                const detail = q.optionDetails?.[i];
                return (
                  <button key={`${i}:${label}`} type="button" className="cmp-option" disabled={sending} aria-pressed={picks.includes(i)} onClick={() => select(i)}>
                    <span className="cmp-option-text">
                      <span className="cmp-option-label">{label}</span>
                      {detail?.description ? <span className="cmp-option-desc">{detail.description}</span> : null}
                    </span>
                    {picks.includes(i) ? (
                      <span className="cmp-option-number cmp-option-check" aria-hidden="true">
                        <Icon name="check" size={12} />
                      </span>
                    ) : i < 9 ? (
                      <span className="cmp-option-number" aria-hidden="true">
                        {i + 1}
                      </span>
                    ) : null}
                  </button>
                );
              })}
            </div>
          ) : null}
          {previewText ? (
            <div className="cmp-preview">
              <div className="cmp-preview-label">Preview{preview !== undefined ? ` · ${q.options[preview]}` : ""}</div>
              <pre className="cmp-preview-code" tabIndex={0} aria-label={`Preview of ${preview !== undefined ? q.options[preview] : "the option"}`}>
                {previewText}
              </pre>
            </div>
          ) : null}
        </div>
      </div>
      <div className="cmp-question-edit">
        <div className="cmp-question-writing">
          <div className="cmp-question-override" id={overrideId} role="status">
            {overrides ? (picks.length === 1 ? "Your text replaces the selected option." : "Your text replaces the selected options.") : null}
          </div>
          {q.multiline ? <textarea rows={3} {...fieldProps} /> : <input {...fieldProps} />}
        </div>
        {overrides ? (
          <IconButton icon="close" label="Clear answer" disabled={sending} onClick={() => {
            setText("");
            field.current?.focus();
          }} />
        ) : null}
      </div>
      {failure ? (
        <div className="cmp-question-failure" role="alert" tabIndex={0}>
          {failure}
        </div>
      ) : null}
      <div className="cmp-question-actions">
        <span className="cmp-spacer" />
        {page > 0 ? <Button disabled={sending} onClick={() => goTo(page - 1)}>Back</Button> : null}
        {last ? (
          <Button variant="primary" disabled={!answered || sending} onClick={submit}>
            Submit
          </Button>
        ) : (
          <Button variant="primary" disabled={!answered} onClick={() => goTo(page + 1)}>
            Next
          </Button>
        )}
      </div>
    </div>
  );
}
