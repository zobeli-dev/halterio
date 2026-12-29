// The bug dialog (docs/design/hive.md §4; crates/ui/src/shell/hive/dialog.rs): what the bug
// should take care of (H6) or a template to start from (H7, H18), the projects it works in,
// and beside them who it is: face, colour and name. It makes a new bug, turns the open session
// into one ("Add this session"), or edits one. Nobody picks a computer, an agent or a model:
// where a new bug lives follows from the picks (`planNewBug`), and the dialog says so in
// one line. Its first turn, the greeting, runs on the agent and model the New session
// canvas would use now.

import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useBackend, useLoadable, useLocalStorageState, useWorkspace } from "../../app/hooks";
import { usePaneDocks } from "../../app/layout";
import { navigate, useOpenChatId } from "../../app/router";
import { MAX_BUG_NAME, MAX_EXTRA_SPACES, OWN_HUE, freshSpecies, type Species } from "../../lib/model/hive";
import { PURPOSE_PLACEHOLDER, cleanPurpose, purposeToSend } from "../../lib/model/hive-purpose";
import { browserTz } from "../../lib/model/hive-templates";
import type { ChatConfig } from "../../lib/model/types";
import { singleLine } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { DEFAULT_CONFIG, LAST_CONFIG_KEY, rememberSessionAccess } from "../composer/Composer";
import { Button, Dialog, Icon, TextField } from "../primitives";
import { openSurface } from "../surfaces/open";
import { FacePicker } from "./FacePicker";
import { OVERVIEW_SURFACE } from "./HiveSection";
import {
  homeLine,
  listedFor,
  pickName,
  pickSummary,
  picksOf,
  planNewBug,
  planTarget,
  samePick,
  type BugPick,
  type PlanInput,
} from "./logic";
import { ProjectsMenu } from "./ProjectsMenu";
import { TemplateList } from "./TemplateList";
import { fieldsAfterPick, templateChoices, type TemplateChoice } from "./pickTemplate";
import { closeBugDialog, firstOpen, useBugDialog } from "./store";
import "./hive.css";

const isConfig = (v: unknown): v is ChatConfig => typeof v === "object" && v !== null && typeof (v as ChatConfig).harness === "string" && typeof (v as ChatConfig).sandbox === "string";

/** The dialog, mounted once (HiveDialogs.tsx); `openBugDialog` shows it. */
export function BugDialog() {
  const mode = useBugDialog();
  // A new key per opening: every field starts from what is there now.
  const [opened, setOpened] = useState(0);
  useEffect(() => {
    if (mode) setOpened((n) => n + 1);
  }, [mode]);
  if (!mode) return null;
  return <BugDialogCard key={opened} />;
}

function BugDialogCard() {
  const mode = useBugDialog();
  const backend = useBackend();
  const ws = useWorkspace();
  const openChatId = useOpenChatId();
  const paneDocks = usePaneDocks();
  // The New session canvas's own choice (src/ui/new-session/NewSession.tsx): what a new session would run on.
  const [config] = useLocalStorageState<ChatConfig>(LAST_CONFIG_KEY, DEFAULT_CONFIG, isConfig);

  const cloudComputers = useStore(backend.cloud.computers, (c) => c.data?.computers);
  const cloud = (cloudComputers?.length ?? 0) > 0;
  const repos = useLoadable("list your GitHub repositories", cloud ? () => backend.cloud.githubRepos() : null, [backend, cloud]);
  const input: PlanInput = useMemo(
    () => ({ projects: ws.projects, deviceById: ws.deviceById, cloud, ...(repos.data?.status === "ok" ? { cloudRepos: repos.data.repos } : {}) }),
    [ws.projects, ws.deviceById, cloud, repos.data],
  );

  const chatId = mode && mode.kind !== "new" ? mode.chatId : undefined;
  const session = chatId !== undefined ? ws.byId.get(chatId) : undefined;
  const isNew = mode?.kind === "new";

  // What the dialog starts from (dialog.rs `open_new_bug`, `open_adopt_bug`, `open_edit_bug`).
  const initial = useMemo(() => {
    if (mode?.kind === "edit") {
      const row = ws.hive.find((b) => b.sessionId === mode.chatId);
      const { picks, kept } = row ? picksOf(input, row) : { picks: [], kept: [] };
      return { species: row?.species ?? freshSpecies(ws.hive), hue: row?.hue, name: session?.chat.title ?? "", purpose: row?.purpose ?? "", picks, kept };
    }
    if (mode?.kind === "adopt") return { species: freshSpecies(ws.hive), hue: undefined, name: session?.chat.title ?? "", purpose: "", picks: [] as BugPick[], kept: [] as string[] };
    // A bug proposed it (ProposalCard.tsx): what it said, the person changes the rest.
    if (mode?.kind === "new" && mode.prefill) return { species: mode.prefill.species, hue: undefined, name: mode.prefill.name, purpose: mode.prefill.purpose, picks: mode.prefill.picks, kept: [] as string[] };
    // A new bug: on the open session's project when there is one, else the only project there is.
    const open = openChatId !== undefined ? ws.byId.get(openChatId) : undefined;
    const onProject = open && ws.projects.some((p) => p.key === open.projectKey) ? open.projectKey : ws.projects.length === 1 ? ws.projects[0]?.key : undefined;
    return { species: freshSpecies(ws.hive), hue: undefined, name: "", purpose: "", picks: onProject !== undefined ? [{ kind: "project", key: onProject } as BugPick] : [], kept: [] as string[] };
    // Only when the dialog opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const [species, setSpecies] = useState<Species>(initial.species);
  // H18: its colour; undefined is the species' own.
  const [hue, setHue] = useState<number | undefined>(initial.hue);
  const [name, setName] = useState(initial.name);
  const [purpose, setPurpose] = useState(initial.purpose);
  // What the field opened with, cleaned: an Edit sends the purpose only when it changed (dialog.rs `opened_purpose`).
  const openedPurpose = cleanPurpose(initial.purpose) ?? "";
  const [picks, setPicks] = useState<BugPick[]>(initial.picks);
  // H7, H18: what a new bug starts from; undefined is blank.
  const [template, setTemplate] = useState<TemplateChoice | undefined>(undefined);
  const choices = useMemo(() => templateChoices(ws.hiveTemplates, browserTz()), [ws.hiveTemplates]);
  /** Start from `next`: it fills the name and the purpose the person didn't type. */
  const start = (next: TemplateChoice | undefined) => {
    const filled = fieldsAfterPick({ name, purpose }, template, next);
    setName(filled.name);
    setPurpose(filled.purpose);
    setTemplate(next);
    setError(undefined);
  };
  // One of the person's own that another device removed meanwhile can't be started from.
  useEffect(() => {
    if (template?.own && !busy && !choices.some((t) => t.id === template.id)) start(undefined);
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, [choices, template]);
  // More than one thing to tick: start with the boxes showing.
  const [multiple, setMultiple] = useState(!isNew || initial.picks.length > 1);
  const [menuOpen, setMenuOpen] = useState(false);
  const [busy, setBusy] = useState(false);
  const [error, setError] = useState<string | undefined>(undefined);
  const trigger = useRef<HTMLButtonElement>(null);
  const alive = useRef(true);
  useEffect(() => {
    alive.current = true;
    return () => void (alive.current = false);
  }, []);

  const trimmed = singleLine(name);
  const plan = isNew ? planNewBug(input, picks) : undefined;
  const valid = trimmed !== "" && trimmed.length <= MAX_BUG_NAME && (!isNew || plan !== undefined) && !busy;
  const onCloud = plan?.home.kind === "cloud";
  const line = busy && onCloud ? "Starting on your Cloud computer. This can take a few minutes: close this and it appears in the Hive when it’s ready." : plan ? homeLine(input, plan) : undefined;
  const title = mode?.kind === "edit" ? "Edit bug" : mode?.kind === "adopt" ? "Add to the Hive" : "New bug";
  const confirm = mode?.kind === "edit" ? "Save" : mode?.kind === "adopt" ? "Add" : busy ? "Creating…" : "Create";
  const summary = pickSummary(
    picks.map((p) => pickName(input, p)),
    isNew,
  );

  // The session it edits went away (deleted elsewhere): nothing to edit.
  useEffect(() => {
    if (chatId !== undefined && ws.loaded && !session) closeBugDialog();
  }, [chatId, ws.loaded, session]);

  const pick = (p: BugPick) => {
    setError(undefined);
    if (!multiple) {
      setPicks([p]);
      setMenuOpen(false);
      return;
    }
    setPicks((prev) => (prev.some((x) => samePick(x, p)) ? prev.filter((x) => !samePick(x, p)) : prev.length <= MAX_EXTRA_SPACES ? [...prev, p] : prev));
  };

  const submit = async () => {
    if (!valid || !mode) return;
    setBusy(true);
    setError(undefined);
    setMenuOpen(false);
    try {
      if (mode.kind === "new") {
        if (!plan) return;
        const said = cleanPurpose(purpose);
        const made = await backend.hive.create({
          name: trimmed,
          species,
          spaceIds: plan.spaceIds,
          githubRepos: plan.githubRepos,
          ...(said !== undefined ? { purpose: said } : {}),
          ...(hue !== undefined ? { hue } : {}),
          ...(template ? { template: template.id } : {}),
          target: planTarget(plan),
          config,
        });
        rememberSessionAccess(made.chatId, config);
        // Still the dialog that asked? It may have been closed while a Cloud computer started.
        if (!alive.current) return;
        closeBugDialog();
        navigate({ name: "session", chatId: made.chatId });
        // The Overview opens with a new bug (not on a phone, where it would cover the greeting).
        if (paneDocks && firstOpen(made.chatId)) openSurface(OVERVIEW_SURFACE, { chatId: made.chatId });
        return;
      }
      const target = session;
      if (!target) return;
      if (target.chat.title !== trimmed) await backend.renameSession(target.id, trimmed);
      const listed = listedFor(input, picks, target.deviceId);
      const row = ws.hive.find((b) => b.sessionId === target.id)?.purpose ?? "";
      const send = purposeToSend(openedPurpose, cleanPurpose(purpose) ?? "", row);
      // The colour only when it changed, so an older engine's row keeps what it has.
      const colour = hue === initial.hue ? {} : { hue: hue ?? OWN_HUE };
      await backend.hive.set(target.id, { species, ...colour, spaceIds: [...initial.kept, ...listed.spaceIds], githubRepos: listed.githubRepos, ...(send !== undefined ? { purpose: send } : {}) });
      closeBugDialog();
    } catch (e) {
      setError(e instanceof Error && e.message !== "" ? e.message : "Couldn’t change the Hive.");
    } finally {
      setBusy(false);
    }
  };

  // What is still missing, beside a Create that can't be pressed: the fields may be out of sight.
  const missing = busy ? undefined : isNew && plan === undefined ? "Choose a project" : trimmed === "" ? "Give it a name" : undefined;
  const onEnter = (e: KeyboardEvent) => {
    if (e.key !== "Enter" || e.shiftKey || e.nativeEvent.isComposing) return;
    e.preventDefault();
    void submit();
  };

  return (
    <Dialog
      open
      onClose={() => (menuOpen ? setMenuOpen(false) : closeBugDialog())}
      title={title}
      width={760}
      actions={
        <>
          {missing !== undefined ? <span className="bug-dialog-missing">{missing}</span> : null}
          <Button onClick={closeBugDialog}>{busy ? "Close" : "Cancel"}</Button>
          <Button variant="primary" disabled={!valid} onClick={() => void submit()}>
            {confirm}
          </Button>
        </>
      }
    >
      <div className="bug-dialog">
        <div className="bug-dialog-job">
          <label htmlFor="bug-dialog-purpose" className="bug-dialog-question">
            {isNew ? "What should it take care of?" : "What does it take care of?"}
          </label>
          <textarea
            id="bug-dialog-purpose"
            className="bug-dialog-purpose"
            rows={3}
            placeholder={isNew ? "Describe it, or pick one to start from" : PURPOSE_PLACEHOLDER}
            value={purpose}
            data-testid="bug-dialog-purpose"
            data-autofocus={isNew ? "" : undefined}
            onChange={(e) => {
              setPurpose(e.target.value);
              setError(undefined);
            }}
            onKeyDown={onEnter}
          />
          {isNew ? <TemplateList all={choices} own={ws.hiveTemplates} picked={template} disabled={busy} onPick={start} /> : null}
          <span className="bug-dialog-label" id="bug-projects-label">
            {isNew ? "Projects" : "Other projects"}
          </span>
          <button
            ref={trigger}
            type="button"
            className="bug-projects"
            aria-haspopup="dialog"
            aria-expanded={menuOpen}
            aria-labelledby="bug-projects-label bug-projects-text"
            data-placeholder={summary.placeholder || undefined}
            disabled={busy}
            onClick={() => setMenuOpen(!menuOpen)}
          >
            <Icon name="folder" size={14} />
            <span id="bug-projects-text" className="bug-projects-text truncate">
              {summary.text}
            </span>
            <Icon name="alt-arrow-down" size={12} />
          </button>
          {line ? <p className="bug-dialog-note">{line}</p> : null}
          {error ? (
            <p className="bug-dialog-error" role="alert">
              {error}
            </p>
          ) : null}
        </div>
        <FacePicker species={species} hue={hue} onSpecies={setSpecies} onHue={setHue}>
          <TextField
            aria-label="Name"
            placeholder="Name"
            value={name}
            maxLength={MAX_BUG_NAME}
            data-autofocus={isNew ? undefined : ""}
            data-testid="bug-dialog-name"
            onChange={(e) => {
              setName(e.target.value);
              setError(undefined);
            }}
            onKeyDown={onEnter}
          />
        </FacePicker>
      </div>
      <ProjectsMenu
        open={menuOpen}
        anchor={trigger}
        input={input}
        picks={picks}
        multiple={multiple}
        reposLoading={cloud && repos.status === "loading"}
        onPick={pick}
        onMultiple={(on) => {
          setMultiple(on);
          if (!on) setPicks((prev) => prev.slice(0, 1));
        }}
        onClose={() => setMenuOpen(false)}
      />
    </Dialog>
  );
}
