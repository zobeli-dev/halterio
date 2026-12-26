// "How agents use Cloud" (docs/design/cloud-providers.md §5): as many machines as they need
// or the person's own maximum, when to warn, and when idle machines stop. Kept by the edge,
// so a change here holds for every app. An edge from before the setting: nothing shows.
// Words in use-rules.ts.

import { useEffect, useId, useRef, useState, type KeyboardEvent } from "react";
import { useBackend } from "../../app/hooks";
import type { AgentUse } from "../../lib/model/cloud-use";
import { useStore } from "../../lib/store";
import { Button, Icon, MenuButton, toastError } from "../primitives";
import { FIRST_MAXIMUM, USE_CHOICES, choiceText, choicesFor, parseMaximum, signInWords, type UseChoice } from "./use-rules";

type Save = (patch: Partial<AgentUse>) => void;

export function UseSection() {
  const backend = useBackend();
  const use = useStore(backend.cloud.use);
  const available = useStore(backend.cloud.computers, (l) => l.data?.available);
  /** Changed here and not saved yet: shown at once, put back when the edge refuses. */
  const [unsaved, setUnsaved] = useState<Partial<AgentUse>>({});
  /** One change at a time, so the last one made is the one kept. */
  const saving = useRef<Promise<unknown>>(Promise.resolve());
  if (!use || !available) return null;
  const shown: AgentUse = { ...use, ...unsaved };
  const save: Save = (patch) => {
    setUnsaved((was) => ({ ...was, ...patch }));
    saving.current = saving.current
      .then(() => backend.cloud.setUse(patch))
      .catch(toastError)
      .finally(() => setUnsaved((was) => Object.fromEntries(Object.entries(was).filter(([key, value]) => !(key in patch) || patch[key as keyof AgentUse] !== value))));
  };
  return (
    <section className="page-section" aria-labelledby="cp-use">
      <h2 className="page-section-title" id="cp-use">
        How agents use Cloud
      </h2>
      <ul className="card cp-list">
        <li className="card-row cp-most">
          <Most value={shown.maxRunning} save={save} />
        </li>
        {(Object.keys(USE_CHOICES) as UseChoice[]).map((key) => (
          <ChoiceRow key={key} field={key} value={shown[key]} save={save} />
        ))}
        {shown.providerSignIns !== undefined ? <SignInsRow on={shown.providerSignIns} save={save} /> : null}
      </ul>
      {use.note !== undefined ? <p className="cp-use-note">{use.note}</p> : null}
    </section>
  );
}

/** "As many as they need", or "At most N at once" with the number to type. */
function Most({ value, save }: { value: number | null; save: Save }) {
  const name = useId();
  const [typed, setTyped] = useState(String(value ?? FIRST_MAXIMUM));
  // Changed elsewhere (another app, or put back): show that. Turned off, the number stays for next time.
  useEffect(() => {
    if (value !== null) setTyped(String(value));
  }, [value]);
  const number = parseMaximum(typed);
  /** Typing a number picks "At most" too; only passing through the field doesn't. */
  const touched = useRef(false);
  const commit = () => {
    if (!touched.current) return;
    touched.current = false;
    if (number === undefined) setTyped(String(value ?? FIRST_MAXIMUM));
    else if (number !== value) save({ maxRunning: number });
  };
  const onKeyDown = (e: KeyboardEvent<HTMLInputElement>) => {
    if (e.key === "Enter") commit();
  };
  return (
    <div role="radiogroup" aria-labelledby="cp-use" className="cp-most-options">
      <label className="cp-most-option">
        <input type="radio" name={name} checked={value === null} onChange={() => save({ maxRunning: null })} />
        <span className="card-row-text">
          <span className="card-row-title">As many as they need</span>
          <span className="card-row-desc cp-most-desc">Agents start the sandboxes their work asks for. Your cloud provider bills you for each one.</span>
        </span>
      </label>
      <div className="cp-most-option">
        <input type="radio" name={name} id={`${name}-most`} checked={value !== null} aria-label={`At most ${typed} at once`} aria-describedby={`${name}-note`} onChange={() => save({ maxRunning: number ?? FIRST_MAXIMUM })} />
        <div className="card-row-text">
          <div className="card-row-title cp-most-line">
            <label htmlFor={`${name}-most`}>At most</label>
            <input
              className="cp-most-number"
              type="number"
              inputMode="numeric"
              min={1}
              max={1000}
              step={1}
              aria-label="The most machines agents may run at once"
              aria-invalid={number === undefined}
              value={typed}
              onChange={(e) => {
                touched.current = true;
                setTyped(e.target.value);
              }}
              onBlur={commit}
              onKeyDown={onKeyDown}
            />
            <label htmlFor={`${name}-most`}>at once</label>
          </div>
          <div className={number === undefined ? "cp-warning" : "card-row-desc cp-most-desc"} id={`${name}-note`} role={number === undefined ? "alert" : undefined}>
            {number === undefined ? "Choose a number from 1 to 1000." : "Counts sandboxes and the machines of Cloud sessions, not the Cloud computers you add. At the maximum an idle one makes room. One at work is never stopped."}
          </div>
        </div>
      </div>
    </div>
  );
}

/** Whether new Cloud computers start with the person's sign-ins at the provider. */
function SignInsRow({ on, save }: { on: boolean; save: Save }) {
  const backend = useBackend();
  const words = useStore(backend.cloud.providers, (l) => l.data);
  const { title, on: given, off } = signInWords(words);
  const id = useId();
  return (
    <li className="card-row cp-choice">
      <div className="card-row-text">
        <div className="card-row-title" id={id}>
          {title}
        </div>
        <div className="card-row-desc cp-most-desc">{on ? given : off}</div>
      </div>
      <button type="button" role="switch" className="cp-switch" aria-checked={on} aria-labelledby={id} onClick={() => save({ providerSignIns: !on })}>
        <span className="cp-switch-knob" />
      </button>
    </li>
  );
}

function ChoiceRow({ field, value, save }: { field: UseChoice; value: number | null; save: Save }) {
  const { label, note, never } = USE_CHOICES[field];
  return (
    <li className="card-row cp-choice">
      <div className="card-row-text">
        <div className="card-row-title">{label}</div>
        <div className="card-row-desc cp-most-desc">{value === null ? never : note}</div>
      </div>
      <MenuButton
        items={choicesFor(field, value).map((v) => ({ label: choiceText(field, v), checked: v === value, onSelect: () => v !== value && save({ [field]: v }) }))}
        placement="bottom-end"
        width={200}
        ariaLabel={label}
        trigger={(props) => (
          <Button {...props} size="sm" variant="subtle" aria-label={`${label}: ${choiceText(field, value)}`}>
            {choiceText(field, value)}
            <Icon name="alt-arrow-down" size={12} />
          </Button>
        )}
      />
    </li>
  );
}
