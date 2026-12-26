// The bug dialog (docs/design/hive.md §4; crates/ui/src/shell/hive/dialog.rs): a face, a
// name, what it is for (H6, optional) and the projects the bug works in. It makes a new bug, turns the open session into
// one ("Add this session"), or edits one. Nobody picks a computer, an agent or a model:
// where a new bug lives follows from the picks (`planNewBug`), and the dialog says so in
// one line. Its first turn, the greeting, runs on the agent and model the New session
// canvas would use now.

import { useEffect, useMemo, useRef, useState, type KeyboardEvent } from "react";
import { useBackend, useLoadable, useLocalStorageState, useWorkspace } from "../../app/hooks";
import { usePaneDocks } from "../../app/layout";
import { navigate, useOpenChatId } from "../../app/router";
import { MAX_BUG_NAME, MAX_EXTRA_SPACES, SPECIES, freshSpecies, speciesLabel, type Species } from "../../lib/model/hive";
import { PURPOSE_PLACEHOLDER, cleanPurpose, purposeToSend } from "../../lib/model/hive-purpose";
import { BLANK_DESCRIPTION, BUG_TEMPLATES, browserTz, purposeAfterPick, templateLine, type BugTemplate } from "../../lib/model/hive-templates";
import type { ChatConfig } from "../../lib/model/types";
import { singleLine } from "../../lib/model/view";
import { useStore } from "../../lib/store";
import { DEFAULT_CONFIG, LAST_CONFIG_KEY, rememberSessionAccess } from "../composer/Composer";
import { Button, Dialog, Icon, Popover, TextField } from "../primitives";
import { openSurface } from "../surfaces/open";
import { FacePlate } from "./Face";
import { OVERVIEW_SURFACE } from "./HiveSection";
import {
  homeLine,
  listedFor,
  matching,
  pickName,
  pickSummary,
  picksOf,
  planNewBug,
  planTarget,
  projectRows,
  repoRows,
  samePick,
  type BugPick,
  type PickRow,
  type PlanInput,
} from "./logic";
import { closeBugDialog, firstOpen, useBugDialog } from "./store";
import "./hive.css";

const isConfig = (v: unknown): v is ChatConfig => typeof v === "object" && v !== null && typeof (v as ChatConfig).harness === "string" && typeof (v as ChatConfig).sandbox === "string";

/** The dialog, mounted once (in the sidebar); `openBugDialog` shows it. */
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
      return { species: row?.species ?? freshSpecies(ws.hive), name: session?.chat.title ?? "", purpose: row?.purpose ?? "", picks, kept };
    }
    if (mode?.kind === "adopt") return { species: freshSpecies(ws.hive), name: session?.chat.title ?? "", purpose: "", picks: [] as BugPick[], kept: [] as string[] };
    // A bug proposed it (ProposalCard.tsx): what it said, the person changes the rest.
    if (mode?.kind === "new" && mode.prefill) return { species: mode.prefill.species, name: mode.prefill.name, purpose: mode.prefill.purpose, picks: mode.prefill.picks, kept: [] as string[] };
    // A new bug: on the open session's project when there is one, else the only project there is.
    const open = openChatId !== undefined ? ws.byId.get(openChatId) : undefined;
    const onProject = open && ws.projects.some((p) => p.key === open.projectKey) ? open.projectKey : ws.projects.length === 1 ? ws.projects[0]?.key : undefined;
    return { species: freshSpecies(ws.hive), name: "", purpose: "", picks: onProject !== undefined ? [{ kind: "project", key: onProject } as BugPick] : [], kept: [] as string[] };
    // Only when the dialog opens.
    // eslint-disable-next-line react-hooks/exhaustive-deps
  }, []);

  const [species, setSpecies] = useState<Species>(initial.species);
  const [name, setName] = useState(initial.name);
  const [purpose, setPurpose] = useState(initial.purpose);
  // What the field opened with, cleaned: an Edit sends the purpose only when it changed (dialog.rs `opened_purpose`).
  const openedPurpose = cleanPurpose(initial.purpose) ?? "";
  const [picks, setPicks] = useState<BugPick[]>(initial.picks);
  // H7: what a new bug starts from; undefined is "Blank".
  const [template, setTemplate] = useState<BugTemplate | undefined>(undefined);
  const [templateMenuOpen, setTemplateMenuOpen] = useState(false);
  const templateTrigger = useRef<HTMLButtonElement>(null);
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
      await backend.hive.set(target.id, { species, spaceIds: [...initial.kept, ...listed.spaceIds], githubRepos: listed.githubRepos, ...(send !== undefined ? { purpose: send } : {}) });
      closeBugDialog();
    } catch (e) {
      setError(e instanceof Error && e.message !== "" ? e.message : "Couldn’t change the Hive.");
    } finally {
      setBusy(false);
    }
  };

  return (
    <Dialog
      open
      onClose={() => {
        if (menuOpen) setMenuOpen(false);
        else if (templateMenuOpen) setTemplateMenuOpen(false);
        else closeBugDialog();
      }}
      title={title}
      width={420}
      actions={
        <>
          <Button onClick={closeBugDialog}>{busy ? "Close" : "Cancel"}</Button>
          <Button variant="primary" disabled={!valid} onClick={() => void submit()}>
            {confirm}
          </Button>
        </>
      }
    >
      <div className="bug-dialog-hero">
        <FacePlate species={species} side={96} pitch={8} />
        <span className="bug-dialog-species">{speciesLabel(species)}</span>
      </div>
      <div className="bug-dialog-faces" role="radiogroup" aria-label="Face">
        {SPECIES.map((s) => (
          <button
            key={s}
            type="button"
            role="radio"
            aria-checked={s === species}
            aria-label={speciesLabel(s)}
            title={speciesLabel(s)}
            className="bug-dialog-face"
            tabIndex={s === species ? 0 : -1}
            onClick={() => setSpecies(s)}
            onKeyDown={(e) => {
              const step = e.key === "ArrowRight" || e.key === "ArrowDown" ? 1 : e.key === "ArrowLeft" || e.key === "ArrowUp" ? -1 : 0;
              if (step === 0) return;
              e.preventDefault();
              const next = SPECIES[(SPECIES.indexOf(s) + step + SPECIES.length) % SPECIES.length] as Species;
              setSpecies(next);
              (e.currentTarget.parentElement?.querySelector(`[aria-label="${speciesLabel(next)}"]`) as HTMLElement | null)?.focus();
            }}
          >
            <FacePlate species={s} side={34} pitch={3} ring={s === species} />
          </button>
        ))}
      </div>
      <TextField
        aria-label="Name"
        placeholder="Name"
        value={name}
        maxLength={MAX_BUG_NAME}
        data-autofocus=""
        onChange={(e) => {
          setName(e.target.value);
          setError(undefined);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void submit();
          }
        }}
      />
      {isNew ? (
        <>
          <span className="bug-dialog-label" id="bug-template-label">
            Start from
          </span>
          <button
            ref={templateTrigger}
            type="button"
            className="bug-projects"
            aria-haspopup="menu"
            aria-expanded={templateMenuOpen}
            aria-labelledby="bug-template-label bug-template-text"
            data-placeholder={template === undefined || undefined}
            data-testid="bug-dialog-template"
            disabled={busy}
            onClick={() => {
              setMenuOpen(false);
              setTemplateMenuOpen(!templateMenuOpen);
            }}
          >
            <Icon name="document" size={14} />
            <span id="bug-template-text" className="bug-projects-text truncate">
              {template?.name ?? "Blank"}
            </span>
            <Icon name="alt-arrow-down" size={12} />
          </button>
          {template ? (
            <p className="bug-dialog-note" data-testid="bug-dialog-template-line">
              {templateLine(template, browserTz())}
            </p>
          ) : null}
          <span className="bug-dialog-gap" aria-hidden="true" />
        </>
      ) : null}
      <TextField
        aria-label="What is it for?"
        placeholder={PURPOSE_PLACEHOLDER}
        value={purpose}
        data-testid="bug-dialog-purpose"
        onChange={(e) => {
          setPurpose(e.target.value);
          setError(undefined);
        }}
        onKeyDown={(e) => {
          if (e.key === "Enter") {
            e.preventDefault();
            void submit();
          }
        }}
      />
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
      {isNew ? (
        <TemplateMenu
          open={templateMenuOpen}
          anchor={templateTrigger}
          picked={template}
          onPick={(next) => {
            setPurpose((field) => purposeAfterPick(field, template, next));
            setTemplate(next);
            setError(undefined);
            setTemplateMenuOpen(false);
          }}
          onClose={() => setTemplateMenuOpen(false)}
        />
      ) : null}
    </Dialog>
  );
}

/** The "Start from" menu (dialog/templates.rs `render_bug_template_menu`): Blank, then the five templates, each with its line. */
function TemplateMenu({ open, anchor, picked, onPick, onClose }: { open: boolean; anchor: React.RefObject<HTMLButtonElement | null>; picked: BugTemplate | undefined; onPick: (t: BugTemplate | undefined) => void; onClose: () => void }) {
  const width = Math.max(320, anchor.current?.getBoundingClientRect().width ?? 320);
  const rows: { t: BugTemplate | undefined; name: string; line: string }[] = [{ t: undefined, name: "Blank", line: BLANK_DESCRIPTION }, ...BUG_TEMPLATES.map((t) => ({ t, name: t.name, line: t.description }))];
  return (
    <Popover open={open} onClose={onClose} anchor={anchor} placement="bottom-start" width={width} ariaLabel="Start from" className="bug-menu-popover">
      <div className="bug-menu" role="menu">
        <div
          className="bug-menu-list"
          onKeyDown={(e) => {
            if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
            const all = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".bug-menu-row"));
            const at = all.indexOf(document.activeElement as HTMLElement);
            e.preventDefault();
            all[Math.min(all.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)))]?.focus();
          }}
        >
          {rows.map((row, i) => {
            const on = row.t?.id === picked?.id;
            return (
              <button key={row.t?.id ?? "blank"} type="button" className="bug-menu-row bug-template-row" role="menuitemradio" aria-checked={on} data-autofocus={i === 0 ? "" : undefined} data-testid={`bug-template-${row.t?.id ?? "blank"}`} onClick={() => onPick(row.t)}>
                <span className="bug-template-text">
                  <span className="bug-menu-name">{row.name}</span>
                  <span className="bug-template-line">{row.line}</span>
                </span>
                {on ? <Icon name="check" size={12} /> : null}
              </button>
            );
          })}
        </div>
      </div>
    </Popover>
  );
}

interface ProjectsMenuProps {
  open: boolean;
  anchor: React.RefObject<HTMLButtonElement | null>;
  input: PlanInput;
  picks: readonly BugPick[];
  multiple: boolean;
  reposLoading: boolean;
  onPick: (pick: BugPick) => void;
  onMultiple: (on: boolean) => void;
  onClose: () => void;
}

/** The projects menu (dialog.rs `render_bug_menu`): search, "Select multiple", Selected, Projects, GitHub, Done. */
function ProjectsMenu({ open, anchor, input, picks, multiple, reposLoading, onPick, onMultiple, onClose }: ProjectsMenuProps) {
  const [query, setQuery] = useState("");
  useEffect(() => {
    if (open) setQuery("");
  }, [open]);
  const projects = useMemo(() => projectRows(input), [input]);
  const repos = useMemo(() => repoRows(input), [input]);
  const ticked = (row: PickRow) => picks.some((p) => samePick(p, row.pick));
  const shownProjects = matching(projects, query);
  const shownRepos = matching(repos, query);
  const selected = multiple ? [...projects, ...repos].filter(ticked).filter((r) => matching([r], query).length > 0) : [];
  const rest = (rows: PickRow[]) => (multiple ? rows.filter((r) => !ticked(r)) : rows);
  const groups: { label: string; rows: PickRow[] }[] = [
    ...(selected.length > 0 ? [{ label: "Selected", rows: selected }] : []),
    { label: "Projects", rows: rest(shownProjects) },
    ...(shownRepos.length > 0 ? [{ label: "GitHub", rows: rest(shownRepos) }] : []),
  ].filter((g) => g.rows.length > 0);
  const nothing = groups.length === 0;
  const width = Math.max(320, anchor.current?.getBoundingClientRect().width ?? 320);

  const onListKey = (e: KeyboardEvent<HTMLDivElement>) => {
    if (e.key !== "ArrowDown" && e.key !== "ArrowUp") return;
    const rows = Array.from(e.currentTarget.querySelectorAll<HTMLElement>(".bug-menu-row"));
    const at = rows.indexOf(document.activeElement as HTMLElement);
    const next = rows[Math.min(rows.length - 1, Math.max(0, at + (e.key === "ArrowDown" ? 1 : -1)))];
    e.preventDefault();
    next?.focus();
  };

  return (
    <Popover open={open} onClose={onClose} anchor={anchor} placement="bottom-start" width={width} ariaLabel="Projects" className="bug-menu-popover">
      <div className="bug-menu">
        <div className="bug-menu-search">
          <TextField
            size="sm"
            bare
            icon="magnifer"
            placeholder="Search projects"
            aria-label="Search projects"
            value={query}
            data-autofocus=""
            onChange={(e) => setQuery(e.target.value)}
            onKeyDown={(e) => {
              if (e.key === "ArrowDown") {
                e.preventDefault();
                (e.currentTarget.closest(".bug-menu")?.querySelector(".bug-menu-row") as HTMLElement | null)?.focus();
              }
            }}
          />
        </div>
        <button type="button" role="switch" aria-checked={multiple} className="bug-menu-toggle" onClick={() => onMultiple(!multiple)}>
          Select multiple
          <span className="bug-switch" aria-hidden="true" />
        </button>
        <div className="bug-menu-list" onKeyDown={onListKey}>
          {nothing ? (
            <div className="bug-menu-empty">{query.trim() !== "" ? "No project matches" : reposLoading ? "Loading…" : "No projects yet"}</div>
          ) : (
            groups.map((g) => (
              <div key={g.label} role="group" aria-label={g.label}>
                <div className="bug-menu-heading">{g.label}</div>
                {g.rows.map((row) => {
                  const on = ticked(row);
                  return (
                    <button
                      key={row.pick.kind === "project" ? `p:${row.pick.key}` : `r:${row.pick.name}`}
                      type="button"
                      className="bug-menu-row"
                      role={multiple ? "menuitemcheckbox" : "menuitemradio"}
                      aria-checked={on}
                      onClick={() => onPick(row.pick)}
                    >
                      {multiple ? (
                        <span className="bug-check" data-ticked={on || undefined} aria-hidden="true">
                          {on ? <Icon name="check" size={10} /> : null}
                        </span>
                      ) : (
                        <Icon name={row.pick.kind === "repo" ? "github-mark" : "folder"} size={14} />
                      )}
                      <span className="bug-menu-name truncate">{row.name}</span>
                      {row.note ? <span className="bug-menu-note truncate">{row.note}</span> : null}
                      {!multiple && on ? <Icon name="check" size={12} /> : null}
                    </button>
                  );
                })}
              </div>
            ))
          )}
        </div>
        {multiple ? (
          <div className="bug-menu-footer">
            <Button variant="primary" onClick={onClose}>
              Done
            </Button>
          </div>
        ) : null}
      </div>
    </Popover>
  );
}
