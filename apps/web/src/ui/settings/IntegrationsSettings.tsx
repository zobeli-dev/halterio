// Settings → Integrations (docs/design/halterio-bot.md §11.6): the Halterio bot for the
// signed-in account. Connect Linear, link GitHub, pick the computer tasks run on, and see
// the recent tasks. "This computer" is the desktop app's alone (a browser takes no tasks).
//
// `IntegrationsSettings` loads through `backend.bot` (the edge's /bot/* over the proxy);
// `IntegrationsView` draws one state, so tests can render each.

import { useCallback, useEffect, useMemo, useRef, useState } from "react";
import { useBackend } from "../../app/hooks";
import { Link } from "../../app/router";
import type { BotSettings, BotTask } from "../../lib/backend/apis/bot";
import type { AccountLockView } from "../../lib/backend/backend";
import { constantStore, useStore } from "../../lib/store";
import { Button, Icon, MenuButton, Pill, Spinner, toastError } from "../primitives";
import { SettingsGroup, SettingsLayout, SettingsRow } from "./SettingsLayout";
import { NOT_AVAILABLE, SUBTITLE, ago, computerLabel, githubLine, linearLine, stateLabel, targetChoices, targetLine, taskTitle } from "./integrations";
import "./integrations.css";

export type AccountState = { kind: "loading" } | { kind: "off" } | { kind: "signedOut" } | { kind: "error"; message: string } | { kind: "ready"; settings: BotSettings };
export type TasksState = { kind: "loading" } | { kind: "error"; message: string } | { kind: "ready"; tasks: BotTask[] };
export type Busy = "linear" | "github" | "unlink-linear" | "unlink-github" | "target";
type Source = "linear" | "github";

export interface IntegrationsActions {
  connectLinear(): void;
  linkGithub(): void;
  disconnect(source: Source): void;
  setTarget(target: string): void;
  retry(): void;
}

export interface IntegrationsViewProps {
  account: AccountState;
  tasks: TasksState;
  /** The account's computers (not phones or browsers), for "Tasks run on". */
  computers: readonly { id: string; name: string }[];
  now: number;
  busy?: Busy;
  /** Linear's consent page is open in another tab. */
  linearPending?: boolean;
  /** Link GitHub found no GitHub sign-in in Halterio. */
  githubSignInFirst?: boolean;
  /** The Disconnect that asks once more. */
  confirm?: Source;
  computerName(id: string): string | undefined;
  /** The task's session is in this workspace and its computer is online. */
  sessionReachable(chatId: string): boolean;
  actions: IntegrationsActions;
}

export function IntegrationsView(props: IntegrationsViewProps) {
  const { account } = props;
  return (
    <SettingsLayout section="integrations" title="Integrations" lede={SUBTITLE}>
      {account.kind === "loading" ? (
        <Message>
          <Spinner label="Loading Integrations" />
          <span>Loading…</span>
        </Message>
      ) : account.kind === "signedOut" ? (
        <Message>Sign in to Halterio to connect Linear and GitHub.</Message>
      ) : account.kind === "off" ? (
        <Message>{NOT_AVAILABLE}</Message>
      ) : account.kind === "error" ? (
        <SettingsGroup>
          <SettingsRow title="Couldn’t load Integrations" description={account.message}>
            <Button size="sm" variant="subtle" onClick={props.actions.retry}>
              Try again
            </Button>
          </SettingsRow>
        </SettingsGroup>
      ) : (
        <>
          <Accounts {...props} settings={account.settings} />
          <Target {...props} settings={account.settings} />
          <Tasks {...props} />
        </>
      )}
    </SettingsLayout>
  );
}

function Message({ children }: { children: React.ReactNode }) {
  return (
    <SettingsGroup>
      <div className="card-row in-message" role="status">
        {children}
      </div>
    </SettingsGroup>
  );
}

function DisconnectButton({ source, busy, confirm, onClick }: { source: Source; busy?: Busy; confirm?: Source; onClick: () => void }) {
  const working = busy === `unlink-${source}`;
  const asking = confirm === source;
  return (
    <Button size="sm" variant={asking ? "danger" : "subtle"} disabled={busy !== undefined} onClick={onClick}>
      {working ? "Disconnecting…" : asking ? "Disconnect for good" : "Disconnect"}
    </Button>
  );
}

function Accounts({ settings, busy, linearPending, githubSignInFirst, confirm, actions }: IntegrationsViewProps & { settings: BotSettings }) {
  const linked = settings.linear.links.length > 0;
  const linearDesc = linearPending && !linked ? "Finish in the Linear tab. This page updates when Linear is connected." : linearLine(settings.linear.links, settings.linear.available);
  return (
    <SettingsGroup title="Accounts">
      <div className="card-row st-row">
        <span className="in-tile" data-source="linear" aria-hidden="true">
          <Icon name="linear-mark" size={16} />
        </span>
        <div className="card-row-text">
          <div className="card-row-title">Linear</div>
          <div className="card-row-desc">{linearDesc}</div>
        </div>
        <div className="st-control">
          {linked ? (
            <DisconnectButton source="linear" busy={busy} confirm={confirm} onClick={() => actions.disconnect("linear")} />
          ) : settings.linear.available ? (
            <Button size="sm" variant="primary" disabled={busy !== undefined} onClick={actions.connectLinear}>
              {busy === "linear" ? "Opening…" : linearPending ? "Open again" : "Connect"}
            </Button>
          ) : null}
        </div>
      </div>
      <div className="card-row st-row">
        <span className="in-tile" aria-hidden="true">
          <Icon name="github-mark" size={16} />
        </span>
        <div className="card-row-text">
          <div className="card-row-title">GitHub</div>
          <div className="card-row-desc">{githubSignInFirst && !settings.github.linked ? "Sign in to GitHub in the Halterio app (Settings → Cloud) first, then link it here." : githubLine(settings, false)}</div>
        </div>
        <div className="st-control in-actions">
          {settings.github.linked ? (
            <>
              {settings.github.installUrl ? (
                <a className="btn btn-subtle btn-sm" href={settings.github.installUrl} target="_blank" rel="noopener noreferrer">
                  Install app
                </a>
              ) : null}
              <DisconnectButton source="github" busy={busy} confirm={confirm} onClick={() => actions.disconnect("github")} />
            </>
          ) : (
            <Button size="sm" variant="primary" disabled={busy !== undefined} onClick={actions.linkGithub}>
              {busy === "github" ? "Linking…" : githubSignInFirst ? "Try again" : "Link"}
            </Button>
          )}
        </div>
      </div>
    </SettingsGroup>
  );
}

function Target({ settings, computers, busy, actions }: IntegrationsViewProps & { settings: BotSettings }) {
  const choices = targetChoices(settings.target, computers);
  const current = choices.find((c) => c.id === settings.target) ?? choices[0]!;
  return (
    <SettingsGroup title="Tasks run on">
      <SettingsRow title="Computer" description={targetLine(settings.target)}>
        <MenuButton
          placement="bottom-end"
          items={choices.map((c) => ({ id: c.id, label: c.label, hint: c.detail, checked: c.id === settings.target, onSelect: () => actions.setTarget(c.id) }))}
          trigger={(props, open) => (
            <button {...props} type="button" className="btn btn-subtle btn-sm in-select" aria-label={`Tasks run on: ${current.label}`} disabled={busy === "target"} data-open={open || undefined}>
              <span className="truncate">{current.label}</span>
              <Icon name="alt-arrow-down" size={12} />
            </button>
          )}
        />
      </SettingsRow>
    </SettingsGroup>
  );
}

function Tasks({ tasks, now, computerName, sessionReachable }: IntegrationsViewProps) {
  return (
    <SettingsGroup title="Recent tasks">
      {tasks.kind === "loading" ? (
        <div className="card-row in-message" role="status">
          <Spinner label="Loading your recent tasks" />
          <span>Loading…</span>
        </div>
      ) : tasks.kind === "error" ? (
        <div className="card-row in-message">{tasks.message}</div>
      ) : tasks.tasks.length === 0 ? (
        <div className="card-row in-message">None yet. Tasks from Linear and GitHub show up here.</div>
      ) : (
        tasks.tasks.map((task) => {
          const state = stateLabel(task.state);
          const open = task.chatId !== undefined && sessionReachable(task.chatId) ? task.chatId : undefined;
          const title = taskTitle(task);
          return (
            <div className="card-row in-task" key={task.id}>
              <span className="in-tile" data-source={task.source} aria-hidden="true">
                <Icon name={task.source === "github" ? "github-mark" : "linear-mark"} size={14} />
              </span>
              <div className="card-row-text">
                <div className="card-row-title truncate">
                  {open ? (
                    <Link to={{ name: "session", chatId: open }} className="in-task-link">
                      {title}
                    </Link>
                  ) : (
                    title
                  )}
                </div>
                <div className="card-row-desc in-meta">
                  <Pill tone={state.tone}>{state.label}</Pill>
                  <span>{computerLabel(task.computer, computerName)}</span>
                  <span>{ago(task.updatedAt, now)}</span>
                  {task.state === "failed" && task.outcome ? <span>{task.outcome}</span> : null}
                </div>
              </div>
              {task.pullRequestUrl ? (
                <a className="btn btn-subtle btn-sm" href={task.pullRequestUrl} target="_blank" rel="noopener noreferrer">
                  <Icon name="pull-request" size={14} />
                  Pull request
                </a>
              ) : null}
            </div>
          );
        })
      )}
    </SettingsGroup>
  );
}

const NO_VIEW = constantStore<AccountLockView>({ enabled: false, approved: false, pending: [], hasRecoveryCode: false });

/** How often the page looks for the Linear link while its consent page is open, and for how long. */
const LINK_POLL_MS = 3_000;
const LINK_POLL_FOR_MS = 10 * 60_000;

export function IntegrationsSettings() {
  const backend = useBackend();
  const auth = useStore(backend.auth);
  const ws = useStore(backend.workspace);
  const lock = useStore(backend.accountLock?.view ?? NO_VIEW, (v) => v);
  const signedIn = backend.kind === "demo" || auth.status === "signedIn";
  const [account, setAccount] = useState<AccountState>(signedIn ? { kind: "loading" } : { kind: "signedOut" });
  const [tasks, setTasks] = useState<TasksState>({ kind: "loading" });
  const [busy, setBusy] = useState<Busy | undefined>();
  const [confirm, setConfirm] = useState<Source | undefined>();
  const [githubSignInFirst, setGithubSignInFirst] = useState(false);
  const [linearPending, setLinearPending] = useState<{ before: number; since: number } | undefined>();
  const live = useRef(true);

  const load = useCallback(async () => {
    if (!signedIn) {
      setAccount({ kind: "signedOut" });
      return;
    }
    const [settings, list] = await Promise.allSettled([backend.bot.settings(), backend.bot.tasks()]);
    if (!live.current) return;
    if (settings.status === "fulfilled") setAccount(settings.value ? { kind: "ready", settings: settings.value } : { kind: "off" });
    else setAccount((before) => (before.kind === "ready" ? before : { kind: "error", message: (settings.reason as Error).message }));
    if (list.status === "fulfilled") setTasks({ kind: "ready", tasks: list.value });
    else setTasks((before) => (before.kind === "ready" ? before : { kind: "error", message: (list.reason as Error).message }));
  }, [backend, signedIn]);

  useEffect(() => {
    live.current = true;
    void load();
    return () => {
      live.current = false;
    };
  }, [load]);

  // While Linear's page is open in another tab: look again until the link lands.
  useEffect(() => {
    if (!linearPending) return;
    const timer = setInterval(() => {
      if (Date.now() - linearPending.since > LINK_POLL_FOR_MS) setLinearPending(undefined);
      else void load();
    }, LINK_POLL_MS);
    return () => clearInterval(timer);
  }, [linearPending, load]);
  useEffect(() => {
    if (linearPending && account.kind === "ready" && account.settings.linear.links.length > linearPending.before) setLinearPending(undefined);
  }, [account, linearPending]);

  const run = (which: Busy, work: () => Promise<void>) => {
    if (busy) return;
    setBusy(which);
    work()
      .catch(toastError)
      .finally(() => live.current && setBusy(undefined));
  };

  const actions: IntegrationsActions = {
    connectLinear() {
      // Opened now, while the click still counts, then pointed at Linear's page.
      const tab = typeof window !== "undefined" ? window.open("", "_blank") : null;
      run("linear", async () => {
        try {
          const url = await backend.bot.linearInstallUrl();
          if (tab) {
            tab.opener = null;
            tab.location.href = url;
          } else window.location.assign(url);
          const before = account.kind === "ready" ? account.settings.linear.links.length : 0;
          setLinearPending({ before, since: Date.now() });
        } catch (error) {
          tab?.close();
          throw error;
        }
      });
    },
    linkGithub() {
      run("github", async () => {
        const result = await backend.bot.linkGithub();
        setGithubSignInFirst(result.kind === "needsGithubSignIn");
        if (result.kind === "linked") await load();
      });
    },
    disconnect(source) {
      if (confirm !== source) {
        setConfirm(source);
        return;
      }
      setConfirm(undefined);
      run(source === "linear" ? "unlink-linear" : "unlink-github", async () => {
        await backend.bot.unlink(source);
        await load();
      });
    },
    setTarget(target) {
      if (account.kind === "ready" && account.settings.target === target) return;
      run("target", async () => {
        await backend.bot.setTarget(target);
        await load();
      });
    },
    retry() {
      setAccount({ kind: "loading" });
      void load();
    },
  };

  const devices = lock.devices ?? [];
  const computers = useMemo(() => {
    const fromDirectory = devices.filter((d) => d.kind === "computer").map((d) => ({ id: d.deviceId, name: d.name }));
    if (fromDirectory.length > 0) return fromDirectory;
    // No directory (the demo): the workspace's own computers that aren't Cloud machines.
    return ws.devices.filter((d) => d.canHost && !d.isCloud).map((d) => ({ id: d.id, name: d.name }));
  }, [devices, ws.devices]);

  return (
    <IntegrationsView
      account={account}
      tasks={tasks}
      computers={computers}
      now={Date.now()}
      busy={busy}
      linearPending={linearPending !== undefined}
      githubSignInFirst={githubSignInFirst}
      confirm={confirm}
      computerName={(id) => computers.find((c) => c.id === id)?.name ?? ws.deviceById.get(id)?.name}
      sessionReachable={(chatId) => ws.byId.get(chatId)?.devicePresence === "online"}
      actions={actions}
    />
  );
}
