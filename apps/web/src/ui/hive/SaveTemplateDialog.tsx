// "Save as template…" (H18, docs/design/hive.md §4): what new bugs can start from, made from a
// bug as it is now: its name, what it takes care of and the rules in its RULES.md and CREW.md.
// The person sees every rule that goes in, as rules can name people, places or projects, and
// unticks what shouldn't: a template is on all their devices.

import { useEffect, useRef, useState } from "react";
import { useBackend, useWorkspace } from "../../app/hooks";
import { MAX_OWN_TEMPLATES, OWN_NAME_CHARS, OWN_TOO_MANY, checkOwnTemplate, newOwnId, rulesOf } from "../../lib/model/hive-own-templates";
import { useStore } from "../../lib/store";
import { Button, Dialog, Spinner, TextField, toast, toastError } from "../primitives";
import { bugName } from "./logic";
import { closeTemplateDialog, useTemplateDialog } from "./store";
import { place } from "./where";
import "./hive.css";

type RuleList = { rules: string[]; crew: string[] };

export function SaveTemplateDialog() {
  const chatId = useTemplateDialog();
  return chatId === null ? null : <Card key={chatId} chatId={chatId} />;
}

function Card({ chatId }: { chatId: string }) {
  const backend = useBackend();
  const ws = useWorkspace();
  const view = ws.byId.get(chatId);
  const files = useStore(backend.hive.files(chatId));
  const [name, setName] = useState(view ? bugName(view) : "");
  const [description, setDescription] = useState("");
  const [purpose, setPurpose] = useState(view?.bug?.purpose ?? "");
  const [found, setFound] = useState<RuleList | undefined>(undefined);
  const [failed, setFailed] = useState<string | undefined>(undefined);
  /** The unticked ones, by list and text. */
  const [out, setOut] = useState<ReadonlySet<string>>(new Set());
  const [busy, setBusy] = useState(false);
  const [problem, setProblem] = useState<string | undefined>(undefined);
  const id = useRef(newOwnId());

  // The rules as the files hold them now, read once: what is listed doesn't change while it is read.
  const listed = files.data?.files;
  useEffect(() => {
    if (!listed || found) return;
    let live = true;
    const read = (file: string) => (listed.some((f) => f.name === file) ? backend.hive.readFile(chatId, file).then(rulesOf) : Promise.resolve([]));
    Promise.all([read("RULES.md"), read("CREW.md")]).then(
      ([rules, crew]) => live && setFound({ rules: [...new Set(rules)], crew: [...new Set(crew)] }),
      (e: unknown) => live && setFailed(e instanceof Error ? e.message : "Couldn’t read its rules."),
    );
    return () => {
      live = false;
    };
  }, [backend, chatId, listed, found]);
  const unreachable = !found && (failed ?? (files.status === "error" ? files.error?.message : files.status === "idle" ? `Its rules are on ${view ? place(ws, view.deviceId) : "its computer"}, which this browser can’t reach now.` : undefined));

  const kept = (list: keyof RuleList) => (found?.[list] ?? []).filter((r) => !out.has(`${list}:${r}`));
  const full = ws.hiveTemplates.length >= MAX_OWN_TEMPLATES;
  const checked = checkOwnTemplate({ id: id.current, name, description, purpose, rules: kept("rules"), crew: kept("crew") });
  const said = problem ?? (full ? OWN_TOO_MANY : found && "problem" in checked ? checked.problem : undefined);
  const save = async () => {
    if (!found || full || busy || !("template" in checked)) return;
    setBusy(true);
    setProblem(undefined);
    const { template } = checked;
    try {
      await backend.hive.saveTemplate(template);
      closeTemplateDialog();
      toast(`Saved “${template.name}”. New bugs can start from it.`, { action: { label: "Undo", run: () => void backend.hive.removeTemplate(template.id).catch(toastError) } });
    } catch (e) {
      setProblem(e instanceof Error && e.message !== "" ? e.message : "Couldn’t save the template. Try again.");
      setBusy(false);
    }
  };
  const toggle = (key: string) =>
    setOut((prev) => {
      const next = new Set(prev);
      if (!next.delete(key)) next.add(key);
      return next;
    });

  return (
    <Dialog
      open
      onClose={closeTemplateDialog}
      title="Save as template"
      width={480}
      actions={
        <>
          <Button onClick={closeTemplateDialog}>Cancel</Button>
          <Button variant="primary" disabled={!found || full || busy || !("template" in checked)} onClick={() => void save()}>
            Save template
          </Button>
        </>
      }
    >
      <div className="bug-save">
        <p>New bugs can start from it, on all your devices. Its timers, its notes and its face don’t go in.</p>
        <TextField label="Name" value={name} maxLength={OWN_NAME_CHARS} data-autofocus="" onChange={(e) => setName(e.target.value)} />
        <TextField label="In a line" placeholder="Optional" value={description} onChange={(e) => setDescription(e.target.value)} />
        <TextField label="What it takes care of" placeholder="Optional" value={purpose} onChange={(e) => setPurpose(e.target.value)} />
        {found ? (
          <>
            <RuleTicks label="Rules" list="rules" rules={found.rules} out={out} onToggle={toggle} />
            <RuleTicks label="Its crew’s rules" list="crew" rules={found.crew} out={out} onToggle={toggle} />
            {found.rules.length + found.crew.length === 0 ? <p>It has no rules yet.</p> : null}
          </>
        ) : unreachable ? (
          <p className="bug-dialog-error" role="alert">
            {unreachable}
          </p>
        ) : (
          <p role="status">
            <Spinner size={11} label="Reading" /> Reading its rules…
          </p>
        )}
        {said !== undefined ? (
          <p className="bug-dialog-error" role="alert">
            {said}
          </p>
        ) : null}
      </div>
    </Dialog>
  );
}

function RuleTicks({ label, list, rules, out, onToggle }: { label: string; list: string; rules: readonly string[]; out: ReadonlySet<string>; onToggle: (key: string) => void }) {
  if (rules.length === 0) return null;
  return (
    <fieldset className="bug-save-rules">
      <legend className="field-label">{label} that go in</legend>
      {rules.map((r) => {
        const key = `${list}:${r}`;
        return (
          <label key={key} className="bug-save-rule">
            <input type="checkbox" checked={!out.has(key)} onChange={() => onToggle(key)} />
            <span>{r}</span>
          </label>
        );
      })}
    </fieldset>
  );
}
