// The templates in the New bug dialog (H18): in view, the person's own first; the picked one
// opens to what it would tell you, its rules and its timer. Pressing it again starts blank.

import { useEffect, useId, useRef, useState } from "react";
import { useBackend } from "../../app/hooks";
import type { OwnTemplate } from "../../lib/model/hive-own-templates";
import { Icon, toastError } from "../primitives";
import { choicesShown, type TemplateChoice } from "./pickTemplate";

export function TemplateList({ all, own, picked, disabled, onPick }: { all: readonly TemplateChoice[]; own: readonly OwnTemplate[]; picked: TemplateChoice | undefined; disabled: boolean; onPick: (t: TemplateChoice | undefined) => void }) {
  const backend = useBackend();
  const labelId = useId();
  const [open, setOpen] = useState(false);
  // Undo stands in the dialog: a toast is out of its reach for the keyboard and a screen reader.
  const [removed, setRemoved] = useState<OwnTemplate | undefined>(undefined);
  const undo = useRef<HTMLButtonElement>(null);
  useEffect(() => {
    undo.current?.focus({ preventScroll: true });
    undo.current?.parentElement?.scrollIntoView({ block: "nearest" });
  }, [removed]);
  const shown = choicesShown(all, picked?.id, open);
  const remove = (id: string) => {
    const kept = own.find((t) => t.id === id);
    if (!kept) return;
    if (picked?.id === id) onPick(undefined);
    backend.hive.removeTemplate(id).then(() => setRemoved(kept), toastError);
  };
  const bringBack = () => {
    if (!removed) return;
    backend.hive.saveTemplate(removed).then(() => setRemoved(undefined), toastError);
  };
  return (
    <div role="group" aria-labelledby={labelId}>
      <span id={labelId} className="bug-dialog-label">
        Or start from one of these
      </span>
      <div role="status">
        {removed ? (
          <p className="bug-template-removed">
            Removed “{removed.name}” from all your devices.{" "}
            <button ref={undo} type="button" onClick={bringBack}>
              Undo
            </button>
          </p>
        ) : null}
      </div>
      <div className="bug-templates">
        {shown.map((t) => {
          const on = t.id === picked?.id;
          return (
            <div key={t.id} className="bug-template" data-on={on || undefined}>
              <div className="bug-template-head">
                <button type="button" className="bug-template-pick" aria-pressed={on} aria-describedby={on ? `${labelId}-detail` : undefined} disabled={disabled} data-testid={`bug-template-${t.id}`} onClick={() => onPick(on ? undefined : t)}>
                  <span className="bug-template-text">
                    <span className="bug-template-name">{t.name}</span>
                    <span className="bug-template-line">{t.line}</span>
                  </span>
                  {t.own ? <span className="bug-template-own">Yours</span> : null}
                  {on ? <Icon name="check" size={12} /> : null}
                </button>
                {t.own ? (
                  <button type="button" className="bug-template-remove" aria-label={`Remove the template ${t.name}`} title="Remove" disabled={disabled} onClick={() => remove(t.id)}>
                    <Icon name="trash-bin-minimalistic" size={14} />
                  </button>
                ) : null}
              </div>
              {on ? <Detail id={`${labelId}-detail`} t={t} /> : null}
            </div>
          );
        })}
      </div>
      {shown.length < all.length || open ? (
        <button type="button" className="bug-template-more" aria-expanded={open} onClick={() => setOpen(!open)}>
          {open ? "Show fewer" : `${all.length - shown.length} more`}
        </button>
      ) : null}
    </div>
  );
}

function Detail({ id, t }: { id: string; t: TemplateChoice }) {
  return (
    <div id={id} className="bug-template-detail">
      {t.example !== undefined ? (
        <>
          <span className="bug-template-heading">It would tell you things like</span>
          <p className="bug-template-example">{t.example}</p>
        </>
      ) : null}
      <Rules label="Its rules" rules={t.rules} />
      <Rules label="Its crew’s rules" rules={t.crew} />
      {t.timers.map((line) => (
        <p key={line} className="bug-template-timer">
          <Icon name="clock-circle" size={12} />
          {line}
        </p>
      ))}
    </div>
  );
}

function Rules({ label, rules }: { label: string; rules: readonly string[] }) {
  if (rules.length === 0) return null;
  return (
    <>
      <span className="bug-template-heading">{label}</span>
      <ul className="bug-template-rules">
        {rules.map((r) => (
          <li key={r}>{r}</li>
        ))}
      </ul>
    </>
  );
}
