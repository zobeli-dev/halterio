// The new-session canvas: the composer, centred, with project and computer chips above
// it and checkout and branch chips below. Above them the colour mark and the headline,
// behind them the theme's two glows, and under them the live line ("3 running · 2 need
// you"; docs/design/halterio-identity.md §8). The first send creates the session and opens
// it; a failure is shown in place and the draft stays.
// specs/theme-assets.md §3.3; pure rules in logic.ts, the pickers in pickers.tsx.

import { useEffect, useMemo, useState } from "react";
import { useBackend, useLoadable, useLocalStorageState, useWorkspace } from "../../app/hooks";
import { navigate } from "../../app/router";
import type { CatalogScope, ImageUpload, NewSessionStep } from "../../lib/backend/backend";
import type { ChatConfig, GithubRepo } from "../../lib/model/types";
import { NO_PROJECT, type CheckoutKind } from "../../lib/model/view";
import { computersOffered } from "../computers/provider-rules";
import { useStore } from "../../lib/store";
// The one cross-folder import the ownership rule allows: the composer's frozen draft API.
import { DEFAULT_CONFIG, DraftComposer, rememberSessionAccess } from "../composer/Composer";
import { Button, EmptyState, type IconName, type MenuItem } from "../primitives";
import { CloudBoot } from "./CloudBoot";
import { bootLine } from "./cloud-boot";
import {
  blockedReason,
  canvasSummary,
  checkoutOptions,
  choiceOf,
  computerRows,
  filterRefs,
  githubChoice,
  githubChoiceRepo,
  gateText,
  githubRows,
  isChoice,
  matchesProject,
  orderProjects,
  pickComputer,
  pickedRef,
  projectForRepo,
  projectHint,
  resolveProject,
  sessionTarget,
  type CanvasSummary,
  type ComputerRow,
} from "./logic";
import { FolderBrowser, MenuChip, SearchChip, type PickRow } from "./pickers";
import "./new-session.css";

/** The waiting text for a send that shows no Cloud card, by the step under way. */
const PROGRESS: Record<NewSessionStep, string> = {
  computer: "Waking the Cloud computer…",
  clone: "Cloning the project…",
  agent: "Starting the session…",
};



const isConfig = (v: unknown): v is ChatConfig => typeof v === "object" && v !== null && typeof (v as ChatConfig).harness === "string" && typeof (v as ChatConfig).sandbox === "string";
const isStringOrNull = (v: unknown): v is string | null => v === null || typeof v === "string";
const isLocalKind = (v: unknown): v is Exclude<CheckoutKind, "cloud"> => v === "local" || v === "newWorktree";

const rowIcon = (row: ComputerRow | undefined): IconName => (row?.isCloud ? "cloud" : "laptop");

export function NewSession() {
  const backend = useBackend();
  const ws = useWorkspace();
  const cloudComputers = useStore(backend.cloud.computers, (c) => c.data?.computers);
  /** The Cloud list is still on its way: which devices are Cloud computers isn't known yet. */
  const cloudLoading = useStore(backend.cloud.computers, (c) => (c.status === "loading" || c.status === "idle") && !c.data);
  const providers = useStore(backend.cloud.providers, (p) => p.data);
  /** A Cloud computer can be added: the account has Cloud, and a provider that runs them can be connected. */
  const cloudOffered = useStore(backend.cloud.computers, (c) => c.data?.available !== false) && computersOffered(providers);
  const [projectChoice, setProjectChoice] = useLocalStorageState<string | null>("halterio.new.project", null, isStringOrNull);
  const [deviceChoice, setDeviceChoice] = useLocalStorageState<string | null>("halterio.new.device", null, isStringOrNull);
  // The last computer that was not a Cloud one, to return to from the checkout menu.
  const [localChoice, setLocalChoice] = useLocalStorageState<string | null>("halterio.new.localDevice", null, isStringOrNull);
  const [config, setConfig] = useLocalStorageState<ChatConfig>("halterio.new.config", DEFAULT_CONFIG, isConfig);
  const [kind, setKind] = useLocalStorageState<Exclude<CheckoutKind, "cloud">>("halterio.new.checkout", "local", isLocalKind);
  const [refName, setRefName] = useState<string | undefined>(undefined);
  const [progress, setProgress] = useState<string | undefined>(undefined);
  const [failure, setFailure] = useState<string | undefined>(undefined);
  /** A send is waiting for its Cloud computer (`choice`, as `choiceOf` stores it) to come up: the card shows, starting or waking it. */
  const [boot, setBoot] = useState<{ line: "start" | "wake"; choice: string } | undefined>(undefined);
  const [browsing, setBrowsing] = useState(false);
  const [addedSpace, setAddedSpace] = useState<string | undefined>(undefined);
  const [pickerOpened, setPickerOpened] = useState(false);

  const projects = useMemo(() => orderProjects(ws.projects, ws.sessions), [ws.projects, ws.sessions]);
  // The live line counts what the sidebar lists: its project filter (Sidebar.tsx's key), when that project still exists.
  const [sidebarProject] = useLocalStorageState<string | null>("halterio.sidebar.project", null, isStringOrNull);
  const filterKey = sidebarProject !== null && ws.projects.some((p) => p.key === sidebarProject) ? sidebarProject : undefined;
  const summary = useMemo(() => canvasSummary(ws.sessions, filterKey), [ws.sessions, filterKey]);
  // A GitHub repository picked from the picker: it stands for the project that covers it once there is one.
  const githubPick = githubChoiceRepo(projectChoice);
  const covering = githubPick !== undefined ? projectForRepo(projects, githubPick) : undefined;
  const project = githubPick !== undefined ? covering : resolveProject(projects, projectChoice);
  const githubRepo = githubPick !== undefined && !covering ? githubPick : undefined;
  const hasCloud = (cloudComputers?.length ?? 0) > 0;
  const rows = useMemo(() => computerRows({ devices: ws.devices, project, githubOnly: githubRepo, cloudComputers, providers }), [ws.devices, project, githubRepo, cloudComputers, providers]);
  const allRows = useMemo(() => computerRows({ devices: ws.devices, project: undefined }), [ws.devices]);
  const computer = pickComputer(rows, deviceChoice, { cloudLoading });
  const device = computer?.device;
  // While there is no Cloud computer to ask, the agents to choose from are those of the person's own.
  const agentsOn = computer?.gate?.kind === "connect" ? rows.find((r) => !r.isCloud && !r.disabled)?.device : device;
  const onCloud = computer?.isCloud ?? false;
  const git = project?.gitDetected ?? githubRepo !== undefined;
  // The repositories: for the picker's GitHub section, and the default branch of one that runs on Cloud.
  const wantRepos = hasCloud && (pickerOpened || githubRepo !== undefined || (onCloud && project?.githubRepo !== undefined));
  const repos = useLoadable("list your GitHub repositories", wantRepos ? () => backend.cloud.githubRepos() : null, [backend, wantRepos]);
  const repoInfo = (fullName: string | undefined): GithubRepo | undefined =>
    fullName !== undefined && repos.data?.status === "ok" ? repos.data.repos.find((r) => r.fullName.toLowerCase() === fullName.toLowerCase()) : undefined;

  // Once a cloned repository is a project, the choice moves to it.
  useEffect(() => {
    if (covering && projectChoice !== covering.key) setProjectChoice(covering.key);
  }, [covering, projectChoice, setProjectChoice]);
  // A project added from the folder browser is selected as soon as the workspace has it.
  useEffect(() => {
    if (addedSpace === undefined) return;
    const made = ws.projects.find((p) => p.spaces.some((s) => s.id === addedSpace));
    if (!made) return;
    setProjectChoice(made.key);
    setAddedSpace(undefined);
  }, [addedSpace, ws.projects, setProjectChoice]);
  // A branch belongs to its project.
  useEffect(() => setRefName(undefined), [project?.key]);

  // Refs come from the chosen computer's checkout, else (for Cloud) from any online computer that has one.
  const refSource = useMemo(() => {
    if (!project || !git) return undefined;
    const online = (deviceId: string) => ws.deviceById.get(deviceId)?.presence === "online";
    const own = device && !onCloud ? project.spaces.find((s) => s.deviceId === device.id && online(s.deviceId)) : undefined;
    return own ?? project.spaces.find((s) => online(s.deviceId));
  }, [project, git, device, onCloud, ws.deviceById]);
  // A repository only on GitHub, or a Cloud project no online computer has: GitHub's branches.
  const cloudRepo = githubRepo ?? (onCloud && !refSource ? project?.githubRepo : undefined);
  const defaultBranch = repoInfo(cloudRepo)?.defaultBranch;
  const refs = useLoadable(
    "list branches",
    cloudRepo !== undefined ? () => backend.cloud.cloudBranches(cloudRepo, defaultBranch) : refSource ? () => backend.catalog(refSource.deviceId).listRefs(refSource.path) : null,
    [backend, cloudRepo, defaultBranch, refSource?.deviceId, refSource?.path],
  );
  const picked = pickedRef(refs.data, refName);

  const target = sessionTarget({ project, githubRepo, computer, kind, picked });
  const blocked = progress ?? blockedReason({ loaded: ws.loaded, computer, rows, target, cloudLoading });
  const cloneText = `Cloning ${githubRepo ?? project?.githubRepo ?? project?.name ?? "the project"}…`;
  /** What the canvas says once the Cloud computer is up: the clone, else the first run. */
  const clones = onCloud && (githubRepo !== undefined || (project !== undefined && !project.spaces.some((s) => s.deviceId === computer?.device?.id)));
  const afterBoot = clones ? cloneText : PROGRESS.agent;

  // The card shows only while the computer is not up: a row that no longer needs starting ends it,
  // also for a computer that was not paired (it pairs under its own id).
  const bootRow = boot ? rows.find((r) => isChoice(r, boot.choice)) : undefined;
  const bootDone = boot !== undefined && bootRow !== undefined && bootRow.boot === undefined && bootRow.device?.presence === "online";
  useEffect(() => {
    if (!bootDone) return;
    setBoot(undefined);
    setProgress(afterBoot);
  }, [bootDone, afterBoot]);
  const scope: CatalogScope | undefined = device && project ? { spaceId: project.spaces.find((s) => s.deviceId === device.id)?.id } : undefined;

  const chooseComputer = (row: ComputerRow) => {
    setDeviceChoice(choiceOf(row));
    if (!row.isCloud) setLocalChoice(row.id);
    setFailure(undefined);
  };
  const chooseKind = (next: CheckoutKind) => {
    setFailure(undefined);
    if (next === "cloud") {
      const cloud = rows.find((r) => r.isCloud && !r.disabled);
      if (cloud) setDeviceChoice(choiceOf(cloud));
      return;
    }
    setKind(next);
    if (onCloud) {
      const local = pickComputer(rows.filter((r) => !r.isCloud), localChoice);
      if (local) setDeviceChoice(local.id);
    }
  };

  const submit = async ({ text, images }: { text: string; images?: ImageUpload[] }) => {
    // Nothing to run it on until the person connects their cloud provider: the draft stays.
    if (computer?.gate) {
      setFailure(gateText(computer.gate).text);
      return Promise.reject(new Error(gateText(computer.gate).text));
    }
    if (!target) return Promise.reject(new Error(blocked ?? "Choose a computer to run on."));
    setFailure(undefined);
    // A Cloud computer that is not up yet: the card shows until it is, then the progress text.
    const starting = onCloud && computer ? computer.boot : undefined;
    setBoot(starting && computer ? { line: starting, choice: choiceOf(computer) } : undefined);
    // The card says it while it shows; the send button is off while the send is in flight anyway.
    setProgress(starting ? undefined : PROGRESS.agent);
    try {
      const made = await backend.createSession({
        prompt: text,
        images,
        config,
        target,
        onProgress: (event) => {
          if (event.step === "computer") {
            if (event.done) {
              setBoot(undefined);
              setProgress(afterBoot);
            } else if (!starting) setProgress(PROGRESS.computer);
            return;
          }
          if (!event.done) {
            setBoot(undefined);
            setProgress(event.step === "clone" ? cloneText : PROGRESS[event.step]);
          }
        },
      });
      rememberSessionAccess(made.chatId, config);
      navigate({ name: "session", chatId: made.chatId });
    } catch (e) {
      setFailure(e instanceof Error && e.message !== "" ? e.message : "Couldn’t start the session.");
      // The provider may be what refused: its state decides what the strip offers.
      if (onCloud) backend.cloud.refresh().catch(() => undefined);
      throw e;
    } finally {
      setBoot(undefined);
      setProgress(undefined);
    }
  };

  const browser = (
    <FolderBrowser
      open={browsing}
      onClose={() => setBrowsing(false)}
      computers={allRows}
      initialDeviceId={device && !onCloud ? device.id : (localChoice ?? undefined)}
      onAdded={setAddedSpace}
    />
  );

  // With a Cloud computer, a GitHub repository can be a project: the canvas shows instead.
  if (ws.loaded && ws.projects.length === 0 && projectChoice !== "" && !hasCloud) {
    const canAdd = allRows.some((r) => !r.isCloud && !r.disabled);
    return (
      <>
        <EmptyState
          logo
          title="Add a project to get started"
          description={canAdd ? "A project is a folder on one of your devices." : "A project is a folder on one of your devices. Sign in to Halterio on a computer, then add a project there."}
          action={
            <span className="ns-empty-actions">
              <Button variant="primary" disabled={!canAdd} onClick={() => setBrowsing(true)}>
                Add a project
              </Button>
              {allRows.some((r) => !r.disabled) ? <Button onClick={() => setProjectChoice("")}>Start without a project</Button> : null}
            </span>
          }
        />
        {browser}
      </>
    );
  }

  const deviceName = (deviceId: string) => ws.deviceById.get(deviceId)?.name;
  const chooseProject = (choice: string) => {
    setProjectChoice(choice);
    setFailure(undefined);
  };
  const githubSection: PickRow[] = !hasCloud
    ? []
    : repos.data?.status === "notConnected"
      ? [
          {
            id: "github:connect",
            label: "Connect GitHub to open your repositories",
            description: "Open Halterio on your computer and connect GitHub in Settings → Cloud.",
            icon: "github-mark",
            section: "GitHub",
            note: true,
            onSelect: () => undefined,
          },
        ]
      : repos.status === "error" && !repos.data
        ? [{ id: "github:error", label: "Couldn’t load your GitHub repositories", description: repos.error?.message, icon: "github-mark", section: "GitHub", note: true, onSelect: () => undefined }]
        : githubRows(repos.data?.status === "ok" ? repos.data.repos : [], projects).map((r) => ({
            id: githubChoice(r.fullName),
            label: r.fullName,
            icon: "github-mark" as IconName,
            hint: r.private ? "Private" : undefined,
            section: "GitHub",
            checked: githubRepo?.toLowerCase() === r.fullName.toLowerCase(),
            onSelect: () => chooseProject(githubChoice(r.fullName)),
          }));
  if (hasCloud && repos.status === "loading" && !repos.data) githubSection.push({ id: "github:loading", label: "Loading your GitHub repositories…", icon: "github-mark", section: "GitHub", note: true, onSelect: () => undefined });
  const projectRows: PickRow[] = [
    ...projects.map((p) => ({
      id: p.key,
      label: p.name,
      icon: "folder" as IconName,
      hint: p.githubRepo ?? projectHint(p, deviceName),
      checked: p.key === project?.key,
      onSelect: () => chooseProject(p.key),
    })),
    ...githubSection,
    // The desktop's two action rows under a hairline (pickers.rs): mint a project, or work in none.
    { id: "add", label: "New project", icon: "plus", pinned: true, separated: true, onSelect: () => setBrowsing(true) },
    { id: "none", label: "Don’t work in a project", icon: "close", checked: !project && githubRepo === undefined, pinned: true, onSelect: () => chooseProject("") },
  ];
  const projectByKey = new Map(projects.map((p) => [p.key, p]));

  const computerItems: MenuItem[] = [
    { type: "heading", label: "Run on" },
    ...rows.map(
      (row): MenuItem => {
        // Why it can't be chosen, under the name; then the short hint would only repeat it.
        const why = row.disabled && row.hint !== "Offline" ? row.disabled : undefined;
        return {
        id: row.id,
        label: row.name,
        icon: rowIcon(row),
        // A long hint ("Asleep — wakes when you send") goes under the name, so the name doesn't truncate.
        hint: why === undefined && row.hint !== undefined && row.hint.length <= 16 ? row.hint : undefined,
        description: why ?? (row.hint !== undefined && row.hint.length > 16 ? row.hint : undefined),
        disabled: row.disabled !== undefined,
        checked: row.id === computer?.id,
        onSelect: () => chooseComputer(row),
        };
      },
    ),
    ...(rows.length > 0 ? [{ type: "separator" } as MenuItem] : []),
    { id: "manage", label: "Manage computers…", icon: "settings-minimalistic", onSelect: () => navigate({ name: "computers" }) },
  ];

  const current: CheckoutKind = onCloud ? "cloud" : kind;
  const options = checkoutOptions(picked, rows, cloudOffered);
  const checkoutItems: MenuItem[] = options.map((o) => ({
    id: o.kind,
    label: o.label,
    icon: o.kind === "cloud" ? "cloud" : o.kind === "newWorktree" ? "worktree" : "folder",
    description: o.disabled ?? o.description,
    disabled: o.disabled !== undefined && o.kind !== current,
    checked: o.kind === current,
    onSelect: () => chooseKind(o.kind),
  }));
  const currentOption = options.find((o) => o.kind === current);

  const refRows: PickRow[] = filterRefs(refs.data ?? [], "").map((r) => ({
    id: r.name,
    label: r.name,
    icon: "git-branch",
    hint: r.current ? "current" : r.worktreePath !== undefined ? "worktree" : undefined,
    checked: r.name === picked?.name,
    onSelect: () => setRefName(r.name),
  }));
  const refStatus =
    refs.status === "loading" && !refs.data
      ? "Loading branches…"
      : refs.status === "error" && !refs.data
        ? refs.error?.message
        : !refSource && cloudRepo === undefined
          ? "Branches show when a computer with this project is online."
          : undefined;

  return (
    <div className="ns">
      <div className="ns-glow" aria-hidden="true" />
      <div className="ns-stack">
        {boot ? null : <CanvasHero />}
        {/* Mounted from the start, so a change of its text is announced: the card's line only, never a frame. */}
        <span className="visually-hidden" role="status">
          {boot ? bootLine(boot.line) : ""}
        </span>
        {boot ? <CloudBoot boot={boot.line} /> : null}
        <div className="ns-chips ns-chips-above">
          <SearchChip
            icon={githubRepo !== undefined ? "github-mark" : "folder"}
            name="Project"
            label={project?.name ?? githubRepo ?? NO_PROJECT}
            width={hasCloud ? 340 : 280}
            placeholder="Search projects…"
            rows={projectRows}
            matches={(row, query) => {
              const p = projectByKey.get(row.id);
              if (p) return matchesProject(p, query);
              // GitHub rows match on the repository; the section's notes always show.
              return githubChoiceRepo(row.id)?.toLowerCase().includes(query.trim().toLowerCase()) ?? false;
            }}
            empty="No projects yet."
            noMatch="No projects match."
            onOpenChange={(open) => open && setPickerOpened(true)}
            footer={
              hasCloud && repos.status === "error" && !repos.data ? (
                <button type="button" className="ns-picker-retry" onClick={() => repos.reload()}>
                  Try loading your GitHub repositories again
                </button>
              ) : undefined
            }
          />
          <MenuChip
            icon={rowIcon(computer)}
            name="Run on"
            label={computer?.name ?? "No computers yet."}
            warn={computer?.disabled !== undefined}
            width={300}
            items={computerItems}
            empty="No computers yet."
          />
        </div>
        <DraftComposer
          deviceId={agentsOn?.id}
          deviceName={agentsOn?.name}
          config={config}
          onConfigChange={setConfig}
          onSubmit={submit}
          blocked={blocked}
          scope={scope}
        />
        <div className="ns-chips ns-chips-below">
          {git && githubRepo === undefined ? <MenuChip icon={current === "cloud" ? "cloud" : current === "newWorktree" ? "worktree" : "folder"} name="Checkout" label={currentOption?.label ?? "Current checkout"} width={264} items={checkoutItems} /> : null}
          {git ? (
            <SearchChip
              icon="git-branch"
              name={current === "newWorktree" ? "Base branch" : "Branch"}
              label={picked?.name ?? (refs.status === "loading" ? "Loading branches…" : "Branch")}
              width={320}
              placeholder="Search branches…"
              rows={refRows}
              matches={(row, query) => row.label.toLowerCase().includes(query.trim().toLowerCase())}
              empty="No refs found."
              noMatch="No refs found."
              status={refStatus}
            />
          ) : null}
        </div>
        <SummaryLine summary={summary} />
        {failure ? (
          <div className="ns-failure" role="alert">
            <span>{failure}</span>
            {computer?.gate ? (
              <Button size="sm" variant="subtle" onClick={() => navigate({ name: "computers" })}>
                {gateText(computer.gate).action}
              </Button>
            ) : null}
            <button type="button" className="ns-failure-dismiss" onClick={() => setFailure(undefined)}>
              Dismiss
            </button>
          </div>
        ) : null}
      </div>
      {browser}
    </div>
  );
}

/** The colour mark (bare in dark, on its tile in light; CSS picks by theme) and the headline. */
function CanvasHero() {
  return (
    <div className="ns-hero">
      <span className="ns-mark" aria-hidden="true">
        <img className="ns-mark-bare" src="/brand/halterio-mark.svg" alt="" draggable={false} />
        <span className="ns-mark-tile">
          <img src="/brand/halterio-tile.svg" alt="" draggable={false} />
        </span>
      </span>
      <h1 className="ns-headline">What should your agents build?</h1>
    </div>
  );
}

/**
 * "3 running · 2 need you" (canvas_summary.rs): absent when both are zero. A periwinkle dot
 * and "N running", a faint "·", an amber dot and "N need you", which opens the session that
 * has waited longest.
 */
function SummaryLine({ summary }: { summary: CanvasSummary }) {
  const { running, needYou, oldestNeedingYou } = summary;
  if (running === 0 && needYou === 0) return null;
  return (
    <div className="ns-summary">
      {running > 0 ? (
        <span className="ns-summary-item">
          <span className="ns-summary-dot ns-summary-dot-running" aria-hidden="true" />
          {running} running
        </span>
      ) : null}
      {running > 0 && needYou > 0 ? (
        <span className="ns-summary-sep" aria-hidden="true">
          ·
        </span>
      ) : null}
      {needYou > 0 ? (
        <button
          type="button"
          className="ns-summary-item ns-summary-needs"
          title="Open the session that has waited longest"
          aria-label={`${needYou === 1 ? "1 needs you" : `${needYou} need you`}. Open the session that has waited longest for you`}
          onClick={() => oldestNeedingYou !== undefined && navigate({ name: "session", chatId: oldestNeedingYou })}
        >
          <span className="ns-summary-dot ns-summary-dot-needs" aria-hidden="true" />
          {needYou === 1 ? "1 needs you" : `${needYou} need you`}
        </button>
      ) : null}
    </div>
  );
}
